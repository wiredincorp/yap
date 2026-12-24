//! Live stereo effect chain: built-in DSP plus hosted plugin stages.
//!
//! Configuration and coefficients are prepared off-thread. Built-in stages are
//! fixed-size Copy state. Plugin stages refer to a slot whose node is installed
//! by a [`ChainUpdate`]; replaced nodes are handed back through a bounded return
//! queue so the audio thread never frees them. The live path performs no
//! allocation, locking or destruction.
use crate::analysis::{AnalysisTap, Telemetry};
use crate::character::{self, Character};
use crate::denoise::{Suppressor, VOICED, VoiceDetector};
use crate::dsp::db_to_gain;
use crate::eq_scope;
use crate::pitch::PitchShifter;
use crate::saturation::{SaturationConfig, Saturator};
use crate::space::{self, DelayConfig, DoublerConfig, ReverbConfig, Space};
use crate::tune::{self, TuneConfig, Tuner};
use rtrb::Producer;
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_1_SQRT_2, LN_2, LOG2_10, LOG10_2, PI};

/// Fast division-free IEEE-754 `log2(x)` for positive normal `f64` (`x >= 1e-12`).
/// Reduces mantissa into `[sqrt(0.5), sqrt(2))` and evaluates `ln(1+u)` via an
/// Estrin-tree polynomial (no divisions, no branches, no libm calls, < 0.0002 dB error).
#[inline(always)]
fn fast_log2_f64(x: f64) -> f64 {
    const SQRT_HALF_BITS: u64 = 0x3FE6_A09E_667F_3BCD;
    const MANT_MASK: u64 = 0x000F_FFFF_FFFF_FFFF;
    let bits = x.to_bits();
    let diff = bits.wrapping_sub(SQRT_HALF_BITS);
    let exp = ((diff as i64) >> 52) as f64;
    let m = f64::from_bits((diff & MANT_MASK).wrapping_add(SQRT_HALF_BITS));
    let u = m - 1.0;
    let u2 = u * u;
    let u4 = u2 * u2;
    let p01 = 1.0 - 0.5 * u;
    let p23 = (1.0 / 3.0) - 0.25 * u;
    let p45 = 0.2 - (1.0 / 6.0) * u;
    let p67 = (1.0 / 7.0) - 0.125 * u;
    let q0 = p01 + u2 * p23;
    let q1 = p45 + u2 * p67;
    let ln_m = u * (q0 + u4 * (q1 + u4 * (1.0 / 9.0)));
    exp + ln_m * (1.0 / LN_2)
}

/// Fast `20 * log10(x)` for positive normal `f64`.
#[inline(always)]
fn fast_db_f64(x: f64) -> f64 {
    (20.0 * LOG10_2) * fast_log2_f64(x)
}

/// Fast IEEE-754 `2^x` for `x` in `[-100.0, 100.0]`.
/// Uses magic-constant rounding + Estrin degree-6 polynomial on `|u| <= ln(2)/2`,
/// giving < 1.2e-7 relative error with zero branches, divisions, or libm calls.
#[inline(always)]
fn fast_exp2_f64(x: f64) -> f64 {
    let x = x.clamp(-100.0, 100.0);
    const MAGIC: f64 = 6_755_399_441_055_744.0; // 2^52 + 2^51
    let k_f = (x + MAGIC) - MAGIC;
    let k = k_f as i64;
    let u = (x - k_f) * LN_2;
    let u2 = u * u;
    let u4 = u2 * u2;
    let p01 = 1.0 + u;
    let p23 = 0.5 + (1.0 / 6.0) * u;
    let p45 = (1.0 / 24.0) + (1.0 / 120.0) * u;
    let poly = (p01 + u2 * p23) + u4 * (p45 + u2 * (1.0 / 720.0));
    let scale = f64::from_bits(((k + 1023) as u64) << 52);
    scale * poly
}

/// Fast `10^x` via `2^(x * log2(10))`.
#[inline(always)]
fn fast_pow10_f64(x: f64) -> f64 {
    fast_exp2_f64(x * LOG2_10)
}

pub const MAX_EFFECTS: usize = 16;

/// Bands one parametric EQ can hold.
pub const MAX_EQ_BANDS: usize = 16;

pub use yap_eq_design::{CUT_SLOPES, EqShape, Placement};
use yap_eq_design::{MAX_SECTIONS, Section, sections};

/// Frames between filter updates of a dynamic EQ band.
const DYNAMIC_STEP: u16 = 16;

/// Soft knee of a dynamic EQ band, in dB.
const DYNAMIC_KNEE_DB: f64 = 6.0;

/// Largest block handed to one stage at a time. Plugin nodes size their
/// buffers and `maxSamplesPerBlock` from this.
pub const MAX_BLOCK_FRAMES: usize = 1024;

/// Fade length used when a chain is replaced, in milliseconds.
const FADE_MS: u32 = 5;

/// How long a voice-aware gate may still open after the last frame that
/// sounded like a voice, in milliseconds. It bridges the dips between words,
/// so only the first word after a pause waits for the voice check.
pub const VOICE_GRACE_MS: f32 = 200.0;

/// Frames of input a plugin stage keeps, so the untouched share of a plugin
/// set below full amount lines up with the plugin's reported latency. A
/// plugin whose latency (plus one block) doesn't fit runs fully wet.
const DRY_DELAY_FRAMES: usize = 1 << 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectKind {
    Gain,
    HighPass,
    Equalizer,
    Gate,
    Compressor,
    Limiter,
    /// A hosted third-party plugin. Its identity is in [`EffectConfig::plugin`].
    Plugin,
    /// Removes steady background noise with almost no delay; see
    /// [`crate::denoise`]. `range_db` limits how much it takes away.
    NoiseSuppression,
    /// Moves the pitch by `semitones`; see [`crate::pitch`].
    Pitch,
    /// A space around the voice; see [`crate::space`]. Like the two after it,
    /// it is added to the voice and `mix` is how much.
    Reverb,
    /// Echoes.
    Delay,
    /// Two more takes of the voice, slightly off, to either side.
    Doubler,
    /// Warmth and grit; see [`crate::saturation`]. `gain_db` trims its output.
    Saturation,
    /// Keeps singing on the right notes; see [`crate::tune`].
    Tune,
}

/// One band of a multi-band parametric EQ.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct EqBand {
    pub shape: EqShape,
    pub enabled: bool,
    pub frequency_hz: f32,
    pub gain_db: f32,
    pub q: f32,
    /// Steepness of a cut band in dB/octave, one of [`CUT_SLOPES`]. Other
    /// shapes ignore it.
    pub slope_db: f32,
    /// Dynamic EQ: how far the gain may move once the band's own level passes
    /// `threshold_db`. Negative turns loud parts down, positive turns them up,
    /// 0 keeps the band static. Bell and shelf bands only.
    pub range_db: f32,
    pub threshold_db: f32,
    /// The part of the stereo signal it works on. Left out of the JSON for
    /// both sides, so older versions read those as before.
    #[serde(skip_serializing_if = "Placement::is_stereo")]
    pub placement: Placement,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            shape: EqShape::Bell,
            enabled: true,
            frequency_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            slope_db: 12.0,
            range_db: 0.0,
            threshold_db: -30.0,
            placement: Placement::Stereo,
        }
    }
}

impl EqBand {
    fn is_dynamic(&self) -> bool {
        self.range_db != 0.0 && self.shape.can_be_dynamic()
    }
}

/// Identifies one hosted plugin instance in a chain.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PluginRef {
    /// Stable instance ID. The engine assigns one when a client leaves it empty.
    pub id: String,
    /// Plugin bundle or module path.
    pub path: String,
    /// Class ID of the audio component, 32 hex digits.
    pub class_id: String,
    pub name: String,
    pub vendor: String,
    /// Base64 component state. Kept by the engine; clients may omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Base64 edit-controller state. Kept by the engine; clients may omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct EffectConfig {
    pub kind: EffectKind,
    pub enabled: bool,
    /// Gain, compressor makeup, or limiter drive (input gain).
    pub gain_db: f32,
    pub frequency_hz: f32,
    pub q: f32,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub ceiling_db: f32,
    /// High-pass steepness in dB/octave, one of [`CUT_SLOPES`].
    pub slope_db: f32,
    /// Compressor soft knee in dB; 0 is a hard knee.
    pub knee_db: f32,
    /// How much of the effect is heard, in percent: below 100 blends the
    /// untouched input back in (parallel processing). The compressor applies
    /// it inside its gain computer; other effects blend after processing, and
    /// a plugin's untouched share is delayed by the plugin's latency.
    pub mix: f32,
    /// Gate attenuation while closed, or the most noise suppression takes
    /// away, in dB; -100 removes all it can.
    pub range_db: f32,
    /// How long the gate stays open after the level falls, in ms.
    pub hold_ms: f32,
    /// Noise suppression runs RNNoise inline: more removal between words for
    /// about 20 ms of delay (see [`crate::denoise::inline_delay_samples`]).
    /// Off, the default, adds no delay. Left out of the JSON when off, so
    /// chains and presets without it read and write as before.
    #[serde(skip_serializing_if = "is_false")]
    pub inline: bool,
    /// Noise suppression runs DeepFilterNet3 ("High quality"): better removal
    /// of noise that overlaps the voice, for more CPU and about 55 ms of
    /// delay (see [`crate::denoise::high_quality_delay_samples`]). Wins over
    /// `inline`. Off, the default; left out of the JSON when off.
    #[serde(skip_serializing_if = "is_false")]
    pub high_quality: bool,
    /// Gate only: open only while RNNoise hears a voice, so a cough, a
    /// keyboard or a door doesn't open it. The voice probability comes from
    /// the nearest noise suppression before the gate, or else from the
    /// gate's own copy of RNNoise's analysis. It adds no delay.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub voice_aware: bool,
    /// Bands of an [`EffectKind::Equalizer`]; empty is flat. `None` means the
    /// single bell described by `frequency_hz`, `gain_db` and `q`, which is
    /// how presets saved before multi-band EQ describe it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bands: Option<Vec<EqBand>>,
    /// Equalizer only: the level of the whole EQ, such as the preamp of a
    /// headphone correction. Left out of the JSON at 0 dB.
    #[serde(skip_serializing_if = "is_zero")]
    pub output_db: f32,
    /// Pitch only: how far it moves, in semitones; 12 is an octave. Left out
    /// of the JSON at 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub semitones: f32,
    /// Compressor only: how it behaves. Left out of the JSON when clean, as
    /// it always was.
    #[serde(skip_serializing_if = "Character::is_clean")]
    pub character: Character,
    /// Reverb, delay and doubler: hear the voice from before the first of the
    /// ones next to each other, not what they made of it. Off, they run one
    /// into the next.
    #[serde(skip_serializing_if = "is_false")]
    pub parallel: bool,
    /// What a [`EffectKind::Reverb`] is set to; `None` is the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb: Option<ReverbConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay: Option<DelayConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doubler: Option<DoublerConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturation: Option<SaturationConfig>,
    /// Tune only. Left out of the JSON by every other effect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tune: Option<TuneConfig>,
    /// A name of its own, such as the headphones a correction is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginRef>,
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self {
            kind: EffectKind::Gain,
            enabled: true,
            gain_db: 0.0,
            frequency_hz: 80.0,
            q: 0.707,
            threshold_db: -45.0,
            ratio: 3.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            ceiling_db: -1.0,
            slope_db: 12.0,
            knee_db: 0.0,
            mix: 100.0,
            range_db: -100.0,
            hold_ms: 0.0,
            inline: false,
            high_quality: false,
            voice_aware: false,
            bands: None,
            output_db: 0.0,
            semitones: 0.0,
            character: Character::Clean,
            parallel: false,
            reverb: None,
            delay: None,
            doubler: None,
            saturation: None,
            tune: None,
            label: None,
            plugin: None,
        }
    }
}

impl EffectConfig {
    /// A Tune that is on and gives others a careful version.
    pub fn has_two_versions(&self) -> bool {
        self.enabled
            && self.kind == EffectKind::Tune
            && self.tune.is_some_and(|tune| tune.two_versions)
    }

    /// The delay this effect adds at `sample_rate`, in samples, when it is
    /// switched on: a pitch change, or noise suppression in high quality or
    /// inline mode. Plugins report their own; other built-in effects add none.
    /// Of Tune's, this is only the part that is always there.
    pub fn delay_samples(&self, sample_rate: u32) -> u32 {
        if self.enabled && self.kind == EffectKind::Tune {
            return tune::fixed_delay_samples(sample_rate, self.has_two_versions());
        }
        if self.enabled && self.kind == EffectKind::Pitch && self.semitones != 0.0 {
            return crate::pitch::delay_samples(sample_rate);
        }
        if !self.enabled || self.kind != EffectKind::NoiseSuppression {
            0
        } else if self.high_quality {
            crate::denoise::high_quality_delay_samples(sample_rate)
        } else if self.inline {
            crate::denoise::inline_delay_samples(sample_rate)
        } else {
            0
        }
    }
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChainConfig {
    pub bypassed: bool,
    pub effects: Vec<EffectConfig>,
}

impl ChainConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.effects.len() > MAX_EFFECTS {
            return Err(format!("at most {MAX_EFFECTS} effects are allowed"));
        }
        let mut ids = Vec::new();
        for effect in &self.effects {
            if effect.kind == EffectKind::Plugin {
                let plugin = effect
                    .plugin
                    .as_ref()
                    .ok_or("a plugin effect needs a plugin reference")?;
                if plugin.path.trim().is_empty() || plugin.path.len() > 1024 {
                    return Err("a plugin effect needs a module path".into());
                }
                if plugin.class_id.len() != 32
                    || !plugin.class_id.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err("a plugin class ID must be 32 hex digits".into());
                }
                if plugin.id.len() > 64 || plugin.name.len() > 256 || plugin.vendor.len() > 256 {
                    return Err("plugin ID, name or vendor is too long".into());
                }
                if !plugin.id.is_empty() {
                    if ids.contains(&plugin.id.as_str()) {
                        return Err("each plugin instance may appear once in a chain".into());
                    }
                    ids.push(plugin.id.as_str());
                }
            }
            if effect.label.as_ref().is_some_and(|label| label.len() > 256) {
                return Err("an effect's name is too long".into());
            }
            if let Some(tune) = &effect.tune {
                tune.validate()?;
            }
            let bands = effect.bands.as_deref().unwrap_or_default();
            if bands.len() > MAX_EQ_BANDS {
                return Err(format!("an EQ holds at most {MAX_EQ_BANDS} bands"));
            }
            if !CUT_SLOPES.contains(&effect.slope_db) {
                return Err("slopeDb must be 6, 12, 18, 24, 36, 48, 72 or 96".into());
            }
            for band in bands {
                if !CUT_SLOPES.contains(&band.slope_db) {
                    return Err("band slopeDb must be 6, 12, 18, 24, 36, 48, 72 or 96".into());
                }
                for (name, value, min, max) in [
                    ("band frequencyHz", band.frequency_hz, 20.0, 20_000.0),
                    ("band gainDb", band.gain_db, -30.0, 30.0),
                    ("band q", band.q, 0.1, 40.0),
                    ("band rangeDb", band.range_db, -30.0, 30.0),
                    ("band thresholdDb", band.threshold_db, -80.0, 0.0),
                ] {
                    if !value.is_finite() || !(min..=max).contains(&value) {
                        return Err(format!("{name} must be finite and between {min} and {max}"));
                    }
                }
            }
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
                (
                    "semitones",
                    effect.semitones,
                    -crate::pitch::MAX_SEMITONES,
                    crate::pitch::MAX_SEMITONES,
                ),
            ] {
                if !value.is_finite() || !(min..=max).contains(&value) {
                    return Err(format!("{name} must be finite and between {min} and {max}"));
                }
            }
            if let Some(reverb) = &effect.reverb {
                reverb.validate()?;
            }
            if let Some(delay) = &effect.delay {
                delay.validate()?;
            }
            if let Some(doubler) = &effect.doubler {
                doubler.validate()?;
            }
            if let Some(saturation) = &effect.saturation {
                saturation.validate()?;
            }
        }
        Ok(())
    }

    /// Delay the built-in effects add at `sample_rate`, in samples; see
    /// [`EffectConfig::delay_samples`]. Plugins report their own.
    pub fn effect_latency_samples(&self, sample_rate: u32) -> u32 {
        if self.bypassed {
            return 0;
        }
        self.effects
            .iter()
            .map(|effect| effect.delay_samples(sample_rate))
            .sum()
    }

    /// The place of the Tune that gives others a careful version, while the
    /// user hears a quick one from there on.
    pub fn careful_tune(&self) -> Option<usize> {
        (!self.bypassed)
            .then(|| self.effects.iter().position(EffectConfig::has_two_versions))
            .flatten()
    }

    /// What the user hears from a Tune with two versions on: the quick one,
    /// and the effects around it that are quick and can run twice. A plugin
    /// can't, so those after Tune are for everyone else. Every effect keeps
    /// its place. `None` without such a Tune.
    fn heard(&self) -> Option<Self> {
        self.careful_tune()?;
        let mut heard = self.clone();
        for effect in &mut heard.effects {
            if let Some(tune) = &mut effect.tune {
                tune.two_versions = false;
            }
            effect.enabled &= !matches!(
                effect.kind,
                EffectKind::Plugin | EffectKind::NoiseSuppression | EffectKind::Pitch
            );
        }
        Some(heard)
    }

    /// Prepares a chain with no plugin nodes; plugin stages pass audio through.
    pub fn prepare(&self, sample_rate: u32) -> Result<PreparedChain, String> {
        self.prepare_with(sample_rate, |_| None)
    }

    /// Prepares a chain. `slot_of` maps each plugin reference to the slot
    /// holding its node; plugins without a slot pass audio through.
    pub fn prepare_with(
        &self,
        sample_rate: u32,
        slot_of: impl Fn(&PluginRef) -> Option<usize>,
    ) -> Result<PreparedChain, String> {
        self.validate()?;
        if !(8_000..=768_000).contains(&sample_rate) {
            return Err("unsupported DSP sample rate".into());
        }
        let mut stages = [Stage::Bypass; MAX_EFFECTS];
        let mut filters = Vec::new();
        let mut eqs = Vec::new();
        let mut pitches = Vec::new();
        let mut spaces = Vec::new();
        let mut saturators = Vec::new();
        let mut compressors = Vec::new();
        let mut denoisers = Vec::new();
        let mut detectors = Vec::new();
        let mut tuners = Vec::new();
        // The last noise suppressor that runs, for voice-aware gates after it.
        let mut last_denoiser = None;
        let mut wet = [1.0f64; MAX_EFFECTS];
        let mut delays = Vec::new();
        let mut delay_of = [NO_DELAY; MAX_EFFECTS];
        if !self.bypassed {
            let rate = sample_rate as f64;
            for (index, (slot, config)) in stages.iter_mut().zip(&self.effects).enumerate() {
                if !config.enabled {
                    continue;
                }
                // The compressor blends inside its gain computer, and two
                // pitches at once would sound like a choir: Tune corrects less.
                if !matches!(config.kind, EffectKind::Compressor | EffectKind::Tune) {
                    wet[index] = f64::from(config.mix) / 100.0;
                }
                let smoothing = |ms: f32| (-1.0 / (f64::from(ms) * rate / 1000.0)).exp();
                *slot = match config.kind {
                    EffectKind::Plugin => match config
                        .plugin
                        .as_ref()
                        .and_then(&slot_of)
                        .filter(|slot| *slot < MAX_EFFECTS)
                    {
                        Some(slot) => {
                            delay_of[index] = delays.len() as u8;
                            delays.push(DryDelay::new(slot as u8));
                            Stage::Plugin(slot as u8)
                        }
                        None => Stage::Bypass,
                    },
                    EffectKind::Gain => Stage::Gain(f64::from(db_to_gain(config.gain_db))),
                    EffectKind::HighPass => {
                        let idx = filters.len() as u8;
                        filters.push(Cascade::design(
                            EqShape::LowCut,
                            config.frequency_hz,
                            0.0,
                            config.q,
                            config.slope_db,
                            rate,
                        ));
                        Stage::Filter(idx)
                    }
                    EffectKind::Equalizer => {
                        let legacy = [EqBand {
                            shape: EqShape::Bell,
                            enabled: true,
                            frequency_hz: config.frequency_hz,
                            gain_db: config.gain_db,
                            q: config.q,
                            ..EqBand::default()
                        }];
                        let bands = config.bands.as_deref().unwrap_or(&legacy);
                        let mut eq = Equalizer {
                            bands: [Band::OFF; MAX_EQ_BANDS],
                            count: bands.len() as u8,
                            gain: f64::from(db_to_gain(config.output_db)),
                        };
                        for (index, band) in bands.iter().enumerate() {
                            // Disabled bands stay in place as identity filters so
                            // the others keep their positions and histories.
                            if band.enabled {
                                eq.bands[index] = Band::new(band, rate);
                            }
                        }
                        let idx = eqs.len() as u8;
                        eqs.push(eq);
                        Stage::Eq(idx)
                    }
                    EffectKind::Pitch if config.semitones == 0.0 => Stage::Bypass,
                    EffectKind::Pitch => {
                        pitches.push(PitchShifter::new(config.semitones, sample_rate));
                        Stage::Pitch(pitches.len() as u8 - 1)
                    }
                    EffectKind::Reverb | EffectKind::Delay | EffectKind::Doubler => {
                        let settings = match config.kind {
                            EffectKind::Reverb => space::Settings::reverb(
                                &config.reverb.unwrap_or_default(),
                                sample_rate,
                            ),
                            EffectKind::Delay => space::Settings::delay(
                                &config.delay.unwrap_or_default(),
                                sample_rate,
                            ),
                            _ => space::Settings::doubler(
                                &config.doubler.unwrap_or_default(),
                                sample_rate,
                            ),
                        };
                        spaces.push(SpaceSlot {
                            state: Box::new(Space::new(&settings, sample_rate)),
                            settings,
                            parallel: config.parallel,
                            moved_to: NOT_MOVED,
                        });
                        Stage::Space(spaces.len() as u8 - 1)
                    }
                    EffectKind::Saturation => {
                        saturators.push(Saturator::new(
                            &config.saturation.unwrap_or_default(),
                            config.gain_db,
                            sample_rate,
                        ));
                        Stage::Saturate(saturators.len() as u8 - 1)
                    }
                    EffectKind::Compressor if !config.character.is_clean() => {
                        compressors.push(character::Compressor::new(
                            &character::Settings {
                                character: config.character,
                                threshold_db: config.threshold_db,
                                ratio: config.ratio,
                                knee_db: config.knee_db,
                                attack_ms: config.attack_ms,
                                release_ms: config.release_ms,
                                makeup_db: config.gain_db,
                                mix: config.mix,
                            },
                            sample_rate,
                        ));
                        Stage::Character(compressors.len() as u8 - 1)
                    }
                    EffectKind::Tune => {
                        let amount = config.mix / 100.0;
                        let tune = config.tune.unwrap_or_default();
                        tuners.push(Tuner::new(sample_rate, tune, amount));
                        Stage::Tune(tuners.len() as u8 - 1)
                    }
                    EffectKind::Gate => Stage::Gate {
                        voice: match (config.voice_aware, last_denoiser) {
                            (false, _) => VoiceSource::Off,
                            (true, Some(denoiser)) => VoiceSource::Denoiser(denoiser),
                            (true, None) => {
                                detectors.push(VoiceDetector::new(sample_rate));
                                VoiceSource::Own(detectors.len() as u8 - 1)
                            }
                        },
                        grace: (f64::from(VOICE_GRACE_MS) * rate / 1000.0) as u32,
                        voiced_left: 0,
                        threshold: f64::from(db_to_gain(config.threshold_db)),
                        attack: smoothing(config.attack_ms),
                        release: smoothing(config.release_ms),
                        gain: 0.0,
                        open: false,
                        envelope: 0.0,
                        floor: if config.range_db <= -100.0 {
                            0.0
                        } else {
                            f64::from(db_to_gain(config.range_db))
                        },
                        hold: (f64::from(config.hold_ms) * rate / 1000.0) as u32,
                        held: 0,
                    },
                    EffectKind::Compressor => {
                        let threshold_db = f64::from(config.threshold_db);
                        let knee_db = f64::from(config.knee_db);
                        let knee_half = knee_db * 0.5;
                        let slope = 1.0 / f64::from(config.ratio) - 1.0;
                        let makeup = f64::from(db_to_gain(config.gain_db));
                        let mix = f64::from(config.mix) / 100.0;
                        let dry = 1.0 - mix;
                        Stage::Compressor {
                            threshold_db,
                            slope,
                            attack: smoothing(config.attack_ms),
                            release: smoothing(config.release_ms),
                            envelope: 0.0,
                            makeup,
                            knee_half,
                            inv_2knee: if knee_db > 0.0 {
                                1.0 / (2.0 * knee_db)
                            } else {
                                0.0
                            },
                            knee_low_lin: 10.0f64.powf((threshold_db - knee_half) / 20.0),
                            mix,
                            dry,
                            unity_gain: dry + mix * makeup,
                        }
                    }
                    EffectKind::Limiter => Stage::Limiter {
                        ceiling: f64::from(db_to_gain(config.ceiling_db)),
                        release: smoothing(config.release_ms),
                        gain: 1.0,
                        drive: f64::from(db_to_gain(config.gain_db)),
                    },
                    EffectKind::NoiseSuppression => {
                        let mut state = Suppressor::new(sample_rate);
                        state.set_range_db(config.range_db);
                        state.set_inline(config.inline);
                        if config.high_quality {
                            state.prepare_high_quality();
                        }
                        state.set_high_quality(config.high_quality);
                        let idx = denoisers.len() as u8;
                        last_denoiser = Some(idx);
                        denoisers.push(DenoiseSlot {
                            range_db: config.range_db,
                            inline: config.inline,
                            high_quality: config.high_quality,
                            state,
                            heard: wet[index],
                        });
                        Stage::Denoise(idx)
                    }
                };
            }
        }
        // Built-in stages below full amount keep their input here to blend
        // it back; a chain without any needs no buffer.
        let dry = if stages.iter().zip(wet).any(|(stage, wet)| {
            wet < 1.0 && !matches!(stage, Stage::Bypass | Stage::Plugin(_) | Stage::Space(_))
        }) {
            touched(MAX_BLOCK_FRAMES * 2)
        } else {
            Box::default()
        };
        let heard = self.heard().map(|heard| heard.prepare(sample_rate));
        Ok(PreparedChain(Box::new(PreparedChainData {
            heard: heard.transpose()?,
            stages,
            filters: filters.into_boxed_slice(),
            eqs: eqs.into_boxed_slice(),
            pitches: pitches.into_boxed_slice(),
            spaces: spaces.into_boxed_slice(),
            saturators: saturators.into_boxed_slice(),
            compressors: compressors.into_boxed_slice(),
            denoisers: denoisers.into_boxed_slice(),
            detectors: detectors.into_boxed_slice(),
            tuners: tuners.into_boxed_slice(),
            sample_rate,
            count: self.effects.len(),
            meters: [StageMeter::default(); MAX_EFFECTS],
            wet,
            dry,
            delays: delays.into_boxed_slice(),
            delay_of,
        })))
    }
}

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl From<Section> for Biquad {
    fn from(section: Section) -> Self {
        Self {
            b: section.b,
            a: section.a,
            z: [[0.0; 2]; 2],
        }
    }
}

impl Biquad {
    const IDENTITY: Self = Self {
        b: [1.0, 0.0, 0.0],
        a: [0.0, 0.0],
        z: [[0.0; 2]; 2],
    };

    fn design(shape: EqShape, frequency_hz: f32, gain_db: f32, q: f32, rate: f64) -> Self {
        Section::design(shape, frequency_hz, gain_db, q, rate).into()
    }

    /// Recomputes coefficients for a dynamic Bell/LowShelf/HighShelf using
    /// precomputed frequency/Q trig constants (`cos`, `alpha`), keeping `self.z`.
    #[inline]
    fn retune_from_trig(&mut self, shape: EqShape, cos: f64, alpha: f64, gain_db: f64) {
        let a = fast_pow10_f64(gain_db * 0.025);
        let (b0, b1, b2, a0, a1, a2) = match shape {
            EqShape::Bell => {
                let alpha_mul = alpha * a;
                let alpha_div = alpha / a;
                let neg_2cos = -2.0 * cos;
                (
                    1.0 + alpha_mul,
                    neg_2cos,
                    1.0 - alpha_mul,
                    1.0 + alpha_div,
                    neg_2cos,
                    1.0 - alpha_div,
                )
            }
            EqShape::LowShelf => {
                let shelf = 2.0 * a.sqrt() * alpha;
                let ap1 = a + 1.0;
                let am1 = a - 1.0;
                let ap1_c = ap1 * cos;
                let am1_c = am1 * cos;
                (
                    a * (ap1 - am1_c + shelf),
                    2.0 * a * (am1 - ap1_c),
                    a * (ap1 - am1_c - shelf),
                    ap1 + am1_c + shelf,
                    -2.0 * (am1 + ap1_c),
                    ap1 + am1_c - shelf,
                )
            }
            EqShape::HighShelf => {
                let shelf = 2.0 * a.sqrt() * alpha;
                let ap1 = a + 1.0;
                let am1 = a - 1.0;
                let ap1_c = ap1 * cos;
                let am1_c = am1 * cos;
                (
                    a * (ap1 + am1_c + shelf),
                    -2.0 * a * (am1 + ap1_c),
                    a * (ap1 + am1_c - shelf),
                    ap1 - am1_c + shelf,
                    2.0 * (am1 - ap1_c),
                    ap1 - am1_c - shelf,
                )
            }
            _ => return,
        };
        let inv_a0 = 1.0 / a0;
        self.b = [b0 * inv_a0, b1 * inv_a0, b2 * inv_a0];
        self.a = [a1 * inv_a0, a2 * inv_a0];
    }

    #[inline]
    fn flush_subnormals(&mut self) {
        for ch in &mut self.z {
            for state in ch {
                if state.abs() < 1e-25 {
                    *state = 0.0;
                }
            }
        }
    }

    #[inline]
    fn process_block(&mut self, left: &mut [f64], right: &mut [f64]) {
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("fma") {
                // SAFETY: FMA + SSE2 available on this CPU.
                unsafe {
                    self.process_block_fma(left, right);
                }
                self.flush_subnormals();
                return;
            }
            // SAFETY: SSE2 is guaranteed on x86_64.
            unsafe {
                self.process_block_sse2(left, right);
            }
            self.flush_subnormals();
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let [b0, b1, b2] = self.b;
            let [a0, a1] = self.a;
            let [mut z0_l, mut z1_l] = self.z[0];
            let [mut z0_r, mut z1_r] = self.z[1];
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let xl = *l;
                let yl = b0 * xl + z0_l;
                z0_l = b1 * xl - a0 * yl + z1_l;
                z1_l = b2 * xl - a1 * yl;
                *l = yl;

                let xr = *r;
                let yr = b0 * xr + z0_r;
                z0_r = b1 * xr - a0 * yr + z1_r;
                z1_r = b2 * xr - a1 * yr;
                *r = yr;
            }
            self.z = [[z0_l, z1_l], [z0_r, z1_r]];
            self.flush_subnormals();
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "fma")]
    unsafe fn process_block_fma(&mut self, left: &mut [f64], right: &mut [f64]) {
        use std::arch::x86_64::*;
        let vb0 = _mm_set1_pd(self.b[0]);
        let vb1 = _mm_set1_pd(self.b[1]);
        let vb2 = _mm_set1_pd(self.b[2]);
        let va0 = _mm_set1_pd(self.a[0]);
        let va1 = _mm_set1_pd(self.a[1]);
        let mut vz0 = _mm_set_pd(self.z[1][0], self.z[0][0]);
        let mut vz1 = _mm_set_pd(self.z[1][1], self.z[0][1]);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let x = _mm_set_pd(*r, *l);
            let y = _mm_fmadd_pd(vb0, x, vz0);
            vz0 = _mm_fnmadd_pd(va0, y, _mm_fmadd_pd(vb1, x, vz1));
            vz1 = _mm_fnmadd_pd(va1, y, _mm_mul_pd(vb2, x));
            *l = _mm_cvtsd_f64(y);
            *r = _mm_cvtsd_f64(_mm_unpackhi_pd(y, y));
        }
        let mut out0 = [0.0f64; 2];
        let mut out1 = [0.0f64; 2];
        // SAFETY: stack arrays of 2 f64s.
        unsafe {
            _mm_storeu_pd(out0.as_mut_ptr(), vz0);
            _mm_storeu_pd(out1.as_mut_ptr(), vz1);
        }
        self.z = [[out0[0], out1[0]], [out0[1], out1[1]]];
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sse2")]
    unsafe fn process_block_sse2(&mut self, left: &mut [f64], right: &mut [f64]) {
        use std::arch::x86_64::*;
        let vb0 = _mm_set1_pd(self.b[0]);
        let vb1 = _mm_set1_pd(self.b[1]);
        let vb2 = _mm_set1_pd(self.b[2]);
        let va0 = _mm_set1_pd(self.a[0]);
        let va1 = _mm_set1_pd(self.a[1]);
        let mut vz0 = _mm_set_pd(self.z[1][0], self.z[0][0]);
        let mut vz1 = _mm_set_pd(self.z[1][1], self.z[0][1]);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let x = _mm_set_pd(*r, *l);
            let y = _mm_add_pd(_mm_mul_pd(vb0, x), vz0);
            vz0 = _mm_add_pd(_mm_sub_pd(_mm_mul_pd(vb1, x), _mm_mul_pd(va0, y)), vz1);
            vz1 = _mm_sub_pd(_mm_mul_pd(vb2, x), _mm_mul_pd(va1, y));
            *l = _mm_cvtsd_f64(y);
            *r = _mm_cvtsd_f64(_mm_unpackhi_pd(y, y));
        }
        let mut out0 = [0.0f64; 2];
        let mut out1 = [0.0f64; 2];
        // SAFETY: stack arrays of 2 f64s.
        unsafe {
            _mm_storeu_pd(out0.as_mut_ptr(), vz0);
            _mm_storeu_pd(out1.as_mut_ptr(), vz1);
        }
        self.z = [[out0[0], out1[0]], [out0[1], out1[1]]];
    }
}

/// Filter sections run one after another; sections past `count` never run.
#[derive(Clone, Copy)]
struct Cascade {
    sections: [Biquad; MAX_SECTIONS],
    count: u8,
}

impl Cascade {
    const IDENTITY: Self = Self {
        sections: [Biquad::IDENTITY; MAX_SECTIONS],
        count: 0,
    };

    fn design(
        shape: EqShape,
        frequency_hz: f32,
        gain_db: f32,
        q: f32,
        slope_db: f32,
        rate: f64,
    ) -> Self {
        let mut cascade = Self::IDENTITY;
        for section in sections(shape, frequency_hz, gain_db, q, slope_db, rate).iter() {
            cascade.sections[usize::from(cascade.count)] = (*section).into();
            cascade.count += 1;
        }
        cascade
    }

    fn keep_history(&mut self, old: &Self) {
        if self.count == old.count {
            for (section, old) in self.sections.iter_mut().zip(&old.sections) {
                section.z = old.z;
            }
        }
    }

    #[inline]
    fn process_block(&mut self, left: &mut [f64], right: &mut [f64]) {
        for section in &mut self.sections[..usize::from(self.count)] {
            section.process_block(left, right);
        }
    }
}

/// One EQ band: its filter and, for a dynamic band, what moves its gain.
#[derive(Clone, Copy)]
struct Band {
    filter: Cascade,
    /// Shape, section count and placement. A rebuilt band continues the live
    /// band's history only when all match.
    key: Option<(EqShape, u8, Placement)>,
    dynamic: Option<Dynamic>,
}

impl Band {
    const OFF: Self = Self {
        filter: Cascade::IDENTITY,
        key: None,
        dynamic: None,
    };

    fn new(band: &EqBand, rate: f64) -> Self {
        let filter = Cascade::design(
            band.shape,
            band.frequency_hz,
            band.gain_db,
            band.q,
            band.slope_db,
            rate,
        );
        Self {
            key: Some((band.shape, filter.count, band.placement)),
            filter,
            dynamic: band.is_dynamic().then(|| Dynamic::new(band, rate)),
        }
    }

    #[inline]
    fn process_block(&mut self, left: &mut [f64], right: &mut [f64]) {
        let Some((_, _, placement)) = self.key else {
            return;
        };
        if placement == Placement::Stereo {
            return self.filter_block(left, right);
        }
        // The side it leaves alone runs as silence, so that neither the
        // filter nor what moves its gain hears it.
        let mut silence = [0.0; MAX_BLOCK_FRAMES];
        let silence = &mut silence[..left.len()];
        let mid_side = matches!(placement, Placement::Mid | Placement::Side);
        if mid_side {
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                (*l, *r) = ((*l + *r) * 0.5, (*l - *r) * 0.5);
            }
        }
        match placement {
            Placement::Left | Placement::Mid => self.filter_block(left, silence),
            _ => self.filter_block(silence, right),
        }
        if mid_side {
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                (*l, *r) = (*l + *r, *l - *r);
            }
        }
    }

    /// How far its gain is moved now, in dB.
    fn moved_db(&self) -> f32 {
        self.dynamic.map_or(0.0, |dynamic| dynamic.delta_db as f32)
    }

    #[inline]
    fn filter_block(&mut self, left: &mut [f64], right: &mut [f64]) {
        if let Some(dynamic) = &mut self.dynamic {
            dynamic.process_block(left, right, &mut self.filter.sections[0]);
        } else {
            self.filter.process_block(left, right);
        }
    }
}

/// Moves a band's gain with the level of what the band acts on, as a dynamic
/// EQ does. Attack and release follow the band's frequency.
#[derive(Clone, Copy)]
struct Dynamic {
    detector: Biquad,
    envelope: f64,
    attack: f64,
    release: f64,
    threshold_db: f64,
    threshold_low_lin: f64,
    range_abs: f64,
    range_sign: f64,
    shape: EqShape,
    cos: f64,
    alpha: f64,
    gain_db: f64,
    /// Gain change in effect now, in dB.
    delta_db: f64,
    countdown: u16,
}

impl Dynamic {
    fn new(band: &EqBand, rate: f64) -> Self {
        let detector = match band.shape {
            EqShape::LowShelf => Biquad::design(
                EqShape::HighCut,
                band.frequency_hz,
                0.0,
                FRAC_1_SQRT_2 as f32,
                rate,
            ),
            EqShape::HighShelf => Biquad::design(
                EqShape::LowCut,
                band.frequency_hz,
                0.0,
                FRAC_1_SQRT_2 as f32,
                rate,
            ),
            _ => Biquad::design(EqShape::BandPass, band.frequency_hz, 0.0, band.q, rate),
        };
        let omega = 2.0 * PI * f64::from(band.frequency_hz).min(rate * 0.45) / rate;
        let (sin, cos) = omega.sin_cos();
        let alpha = sin / (2.0 * f64::from(band.q));
        // Low bands need slower envelopes, or they follow single cycles.
        let attack_ms = (2000.0 / f64::from(band.frequency_hz)).clamp(1.0, 20.0);
        let release_ms = (attack_ms * 30.0).clamp(60.0, 400.0);
        let coefficient = |ms: f64| (-1.0 / (ms * rate / 1000.0)).exp();
        let threshold_db = f64::from(band.threshold_db);
        let range_db = f64::from(band.range_db);
        Self {
            detector,
            envelope: 0.0,
            attack: coefficient(attack_ms),
            release: coefficient(release_ms),
            threshold_db,
            threshold_low_lin: 10.0f64.powf((threshold_db - DYNAMIC_KNEE_DB * 0.5) / 20.0),
            range_abs: range_db.abs(),
            range_sign: range_db.signum(),
            shape: band.shape,
            cos,
            alpha,
            gain_db: f64::from(band.gain_db),
            delta_db: 0.0,
            countdown: 0,
        }
    }

    /// The overshoot above the threshold through a soft knee, capped at the range.
    #[inline]
    fn target(&self, envelope: f64) -> f64 {
        if envelope <= self.threshold_low_lin {
            return 0.0;
        }
        let over = fast_db_f64(envelope.max(1e-12)) - self.threshold_db;
        let amount = if over <= -DYNAMIC_KNEE_DB * 0.5 {
            0.0
        } else if over >= DYNAMIC_KNEE_DB * 0.5 {
            over
        } else {
            let x = over + DYNAMIC_KNEE_DB * 0.5;
            (x * x) * (1.0 / (2.0 * DYNAMIC_KNEE_DB))
        };
        amount.min(self.range_abs) * self.range_sign
    }

    /// Processes a block for a dynamic band in chunks up to `DYNAMIC_STEP`,
    /// pinning both detector and filter biquads in registers with zero
    /// per-frame countdown branching or redundant trig recomputation.
    fn process_block(&mut self, left: &mut [f64], right: &mut [f64], filter: &mut Biquad) {
        let frames = left.len();
        let [db0, db1, db2] = self.detector.b;
        let [da0, da1] = self.detector.a;
        let [mut dz0_l, mut dz1_l] = self.detector.z[0];
        let [mut dz0_r, mut dz1_r] = self.detector.z[1];
        let mut envelope = self.envelope;
        let attack = self.attack;
        let release = self.release;

        let [mut fb0, mut fb1, mut fb2] = filter.b;
        let [mut fa0, mut fa1] = filter.a;
        let [mut fz0_l, mut fz1_l] = filter.z[0];
        let [mut fz0_r, mut fz1_r] = filter.z[1];

        let mut pos = 0;
        while pos < frames {
            if self.countdown == 0 {
                let xl = left[pos];
                let xr = right[pos];
                let pl = db0 * xl + dz0_l;
                dz0_l = db1 * xl - da0 * pl + dz1_l;
                dz1_l = db2 * xl - da1 * pl;
                let pr = db0 * xr + dz0_r;
                dz0_r = db1 * xr - da0 * pr + dz1_r;
                dz1_r = db2 * xr - da1 * pr;
                let level = pl.abs().max(pr.abs());
                let coeff = if level > envelope { attack } else { release };
                envelope = level + coeff * (envelope - level);

                self.countdown = DYNAMIC_STEP;
                let target = self.target(envelope);
                if (target - self.delta_db).abs() >= 0.01 {
                    self.delta_db = target;
                    let gain = (self.gain_db + target).clamp(-36.0, 36.0);
                    filter.retune_from_trig(self.shape, self.cos, self.alpha, gain);
                    [fb0, fb1, fb2] = filter.b;
                    [fa0, fa1] = filter.a;
                }

                let yl = fb0 * xl + fz0_l;
                fz0_l = fb1 * xl - fa0 * yl + fz1_l;
                fz1_l = fb2 * xl - fa1 * yl;
                left[pos] = yl;

                let yr = fb0 * xr + fz0_r;
                fz0_r = fb1 * xr - fa0 * yr + fz1_r;
                fz1_r = fb2 * xr - fa1 * yr;
                right[pos] = yr;

                pos += 1;
            } else {
                let run = (frames - pos).min(usize::from(self.countdown));
                let end = pos + run;
                for (l, r) in left[pos..end].iter_mut().zip(&mut right[pos..end]) {
                    let xl = *l;
                    let xr = *r;

                    let pl = db0 * xl + dz0_l;
                    dz0_l = db1 * xl - da0 * pl + dz1_l;
                    dz1_l = db2 * xl - da1 * pl;

                    let pr = db0 * xr + dz0_r;
                    dz0_r = db1 * xr - da0 * pr + dz1_r;
                    dz1_r = db2 * xr - da1 * pr;

                    let level = pl.abs().max(pr.abs());
                    let coeff = if level > envelope { attack } else { release };
                    envelope = level + coeff * (envelope - level);

                    let yl = fb0 * xl + fz0_l;
                    fz0_l = fb1 * xl - fa0 * yl + fz1_l;
                    fz1_l = fb2 * xl - fa1 * yl;
                    *l = yl;

                    let yr = fb0 * xr + fz0_r;
                    fz0_r = fb1 * xr - fa0 * yr + fz1_r;
                    fz1_r = fb2 * xr - fa1 * yr;
                    *r = yr;
                }
                self.countdown -= run as u16;
                pos = end;
            }
        }

        self.envelope = envelope;
        self.detector.z = [[dz0_l, dz1_l], [dz0_r, dz1_r]];
        self.detector.flush_subnormals();
        filter.z = [[fz0_l, fz1_l], [fz0_r, fz1_r]];
        filter.flush_subnormals();
    }
}

/// Cascaded EQ bands; bands past `count` are never run.
#[derive(Clone, Copy)]
struct Equalizer {
    bands: [Band; MAX_EQ_BANDS],
    count: u8,
    /// Level of the whole EQ, after its bands.
    gain: f64,
}

/// Compact per-stage state (~104 bytes instead of ~4 KB). Large filter/EQ
/// states live in `PreparedChainData`'s side arrays, allocated off-thread and
/// retired via `Retired::Other` so the audio thread never allocates or frees.
#[derive(Clone, Copy)]
enum Stage {
    Bypass,
    /// Runs the plugin node installed in this slot.
    Plugin(u8),
    /// Index into `PreparedChainData::denoisers`. Like a plugin, it runs
    /// once per block and keeps its state across edits.
    Denoise(u8),
    Gain(f64),
    /// Index into `PreparedChainData::filters`.
    Filter(u8),
    /// Index into `PreparedChainData::eqs`.
    Eq(u8),
    /// Index into `PreparedChainData::pitches`.
    Pitch(u8),
    /// Index into `PreparedChainData::spaces`. Like a plugin, it runs once per
    /// block and keeps its state across edits.
    Space(u8),
    /// Index into `PreparedChainData::saturators`.
    Saturate(u8),
    /// Index into `PreparedChainData::compressors`: one that isn't clean.
    Character(u8),
    /// Index into `PreparedChainData::tuners`. Like noise suppression, it runs
    /// once per block and keeps its state across edits.
    Tune(u8),
    Gate {
        threshold: f64,
        attack: f64,
        release: f64,
        gain: f64,
        open: bool,
        envelope: f64,
        /// Gain while closed.
        floor: f64,
        /// Frames the gate stays open after the level falls.
        hold: u32,
        held: u32,
        /// Where a voice-aware gate hears whether someone is talking.
        voice: VoiceSource,
        /// Frames a voiced frame lets the gate open for; see [`VOICE_GRACE_MS`].
        grace: u32,
        /// Frames left of that.
        voiced_left: u32,
    },
    Compressor {
        threshold_db: f64,
        slope: f64,
        attack: f64,
        release: f64,
        envelope: f64,
        makeup: f64,
        knee_half: f64,
        inv_2knee: f64,
        knee_low_lin: f64,
        /// Wet share, 0 to 1.
        mix: f64,
        dry: f64,
        /// `dry + mix * makeup`: exact gain when below the knee.
        unity_gain: f64,
    },
    Limiter {
        ceiling: f64,
        release: f64,
        gain: f64,
        drive: f64,
    },
}

/// Where a gate hears whether someone is talking.
#[derive(Clone, Copy, PartialEq, Eq)]
enum VoiceSource {
    /// A plain gate: the level alone opens it.
    Off,
    /// The noise suppressor at this index of `PreparedChainData::denoisers`,
    /// which runs earlier in the chain on the same block.
    Denoiser(u8),
    /// The gate's own detector, at this index of `PreparedChainData::detectors`.
    Own(u8),
}

#[inline]
fn block_peak(left: &[f64], right: &[f64]) -> f64 {
    let mut peak = 0.0f64;
    for (&l, &r) in left.iter().zip(right) {
        peak = peak.max(l.abs()).max(r.abs());
    }
    peak
}

/// What one stage did since the editors last asked.
#[derive(Clone, Copy, Default)]
struct StageMeter {
    /// Highest input sample.
    input: f32,
    /// Deepest gain reduction, in dB as a positive number.
    reduction_db: f32,
}

/// Fully prepared DSP state, heap-allocated so `ChainUpdate` stays small in
/// async control frames and swaps in O(1) on the audio thread; replaced states
/// are returned through [`Retired::Other`] so the audio thread never frees.
#[derive(Clone)]
pub struct PreparedChain(Box<PreparedChainData>);

/// A noise suppressor and the range its effect asks for. The state moves to
/// each new chain on the audio thread (see [`PreparedChain::adopt_denoisers`]),
/// so an edit never restarts it.
#[derive(Clone)]
struct DenoiseSlot {
    range_db: f32,
    inline: bool,
    high_quality: bool,
    state: Box<Suppressor>,
    /// Wet share heard at the end of the last block. It runs once per block,
    /// outside the chain's crossfade, so a change of amount ramps from here.
    heard: f64,
}

/// A reverb, delay or doubler and what its effect asks for. The state moves to
/// each new chain on the audio thread, so a tail goes on through an edit.
#[derive(Clone)]
struct SpaceSlot {
    state: Box<Space>,
    settings: space::Settings,
    parallel: bool,
    /// Once this chain is going out: where in the new one its state went, or
    /// [`NOT_MOVED`].
    moved_to: u8,
}

const NOT_MOVED: u8 = u8::MAX;

/// No [`DryDelay`] for a stage.
const NO_DELAY: u8 = u8::MAX;

/// A zeroed buffer whose pages are already committed, so the audio thread
/// never takes a page fault on first use.
fn touched<T: Copy + Default>(len: usize) -> Box<[T]> {
    let mut buffer = vec![T::default(); len].into_boxed_slice();
    for index in (0..len).step_by(512) {
        // SAFETY: in bounds; volatile so the zero store isn't elided.
        unsafe { std::ptr::write_volatile(buffer.as_mut_ptr().add(index), T::default()) };
    }
    buffer
}

/// The untouched input of a plugin stage, kept so a plugin set below full
/// amount can blend it back delayed by the plugin's latency (an undelayed
/// blend would comb-filter). Every plugin stage keeps one, so its history is
/// ready the moment the amount drops below 100%; it moves to each new chain
/// on the audio thread, like a noise suppressor.
#[derive(Clone)]
struct DryDelay {
    /// The plugin node slot this belongs to.
    slot: u8,
    /// Interleaved stereo, [`DRY_DELAY_FRAMES`] frames.
    ring: Box<[f32]>,
    /// Next frame to write.
    write: usize,
    /// Frames written so far, up to the ring's length.
    filled: usize,
    /// Wet share heard at the end of the last block.
    heard: f64,
}

impl DryDelay {
    fn new(slot: u8) -> Self {
        Self {
            slot,
            ring: touched(DRY_DELAY_FRAMES * 2),
            write: 0,
            filled: 0,
            heard: 1.0,
        }
    }

    /// Keeps `block` (interleaved) as the newest input.
    fn push(&mut self, block: &[f32]) {
        let frames = block.len() / 2;
        let mut start = self.write;
        let mut rest = block;
        while !rest.is_empty() {
            let take = (DRY_DELAY_FRAMES - start).min(rest.len() / 2);
            self.ring[start * 2..(start + take) * 2].copy_from_slice(&rest[..take * 2]);
            rest = &rest[take * 2..];
            start = (start + take) % DRY_DELAY_FRAMES;
        }
        self.write = start;
        self.filled = (self.filled + frames).min(DRY_DELAY_FRAMES);
    }

    /// Blends the input pushed `latency` frames before each frame of `block`
    /// (the plugin's output) back in, ramping the wet share to `target`.
    fn blend(&mut self, block: &mut [f32], latency: usize, target: f64) {
        let frames = block.len() / 2;
        // Not enough history yet (a plugin just added) or more latency than
        // the ring holds: stay fully wet rather than blend in silence.
        let target = if latency + frames > self.filled || latency + frames > DRY_DELAY_FRAMES {
            1.0
        } else {
            target
        };
        if self.heard >= 1.0 && target >= 1.0 {
            return;
        }
        // `write` is just past this block; its first frame went in at `first`.
        let first = (self.write + DRY_DELAY_FRAMES - frames) % DRY_DELAY_FRAMES;
        let mut read = (first + DRY_DELAY_FRAMES - latency) % DRY_DELAY_FRAMES;
        let step = (target - self.heard) / frames.max(1) as f64;
        let mut wet = self.heard;
        for frame in block.as_chunks_mut::<2>().0 {
            wet += step;
            let dry = [self.ring[read * 2], self.ring[read * 2 + 1]];
            let w = wet as f32;
            *frame = [
                dry[0] + (frame[0] - dry[0]) * w,
                dry[1] + (frame[1] - dry[1]) * w,
            ];
            read = (read + 1) % DRY_DELAY_FRAMES;
        }
        self.heard = target;
    }
}

#[derive(Clone)]
struct PreparedChainData {
    stages: [Stage; MAX_EFFECTS],
    filters: Box<[Cascade]>,
    eqs: Box<[Equalizer]>,
    pitches: Box<[PitchShifter]>,
    spaces: Box<[SpaceSlot]>,
    saturators: Box<[Saturator]>,
    compressors: Box<[character::Compressor]>,
    denoisers: Box<[DenoiseSlot]>,
    /// Voice detectors of voice-aware gates with no noise suppression before
    /// them. Like suppressors, they move to each new chain in order.
    detectors: Box<[Box<VoiceDetector>]>,
    /// These move to each new chain in order too.
    tuners: Box<[Tuner]>,
    /// The user's own branch; see [`ChainConfig::heard`].
    heard: Option<PreparedChain>,
    sample_rate: u32,
    count: usize,
    meters: [StageMeter; MAX_EFFECTS],
    /// Wet share of each stage, 0 to 1 (the effect's amount); 1 is fully
    /// processed. The compressor's lives in its stage.
    wet: [f64; MAX_EFFECTS],
    /// The input of a built-in stage below full amount, planar: left in the
    /// first half, right in the second. Empty when no stage needs it.
    dry: Box<[f64]>,
    /// Dry paths of the plugin stages; see [`DryDelay`].
    delays: Box<[DryDelay]>,
    /// Index into `delays` for each stage, or [`NO_DELAY`].
    delay_of: [u8; MAX_EFFECTS],
}

impl DenoiseSlot {
    /// Whether this suppressor holds the voice back.
    fn delays(&self) -> bool {
        self.inline || self.high_quality
    }
}

impl PreparedChain {
    /// What runs once at each position (a plugin slot, or `u8::MAX` for a
    /// noise suppressor, `u8::MAX - 1` in inline mode, `u8::MAX - 2` in high
    /// quality mode, one value below that for each kind of [`Space`], then
    /// `u8::MAX - 6` for Tune and `u8::MAX - 7` for its careful version), so
    /// two chains can be compared. Switching mode
    /// moves the voice, so it counts as a new layout and the whole chain
    /// crossfades.
    fn plugin_layout(&self) -> impl Iterator<Item = Option<u8>> + '_ {
        self.0.stages[..self.0.count]
            .iter()
            .map(|stage| match stage {
                Stage::Plugin(slot) => Some(*slot),
                Stage::Denoise(slot) => Some(match self.0.denoisers.get(usize::from(*slot)) {
                    Some(d) if d.high_quality => u8::MAX - 2,
                    Some(d) if d.inline => u8::MAX - 1,
                    _ => u8::MAX,
                }),
                Stage::Space(slot) => self
                    .0
                    .spaces
                    .get(usize::from(*slot))
                    .map(|space| u8::MAX - 3 - space.settings.kind()),
                Stage::Tune(slot) => Some(match self.0.tuners.get(usize::from(*slot)) {
                    Some(tuner) if tuner.is_careful() => u8::MAX - 7,
                    _ => u8::MAX - 6,
                }),
                _ => None,
            })
    }

    /// Takes over the running noise suppressors and tuners of `live`, in order, so an
    /// edit doesn't restart them. `live` keeps a frozen copy of each filter
    /// for its fade-out (see [`Suppressor::freeze_from`]). Called on the
    /// audio thread: it swaps pointers and copies buffers, nothing more. The
    /// fresh states go back with the retired chain.
    fn adopt_denoisers(&mut self, live: &mut Self) {
        for (new, old) in self.0.denoisers.iter_mut().zip(live.0.denoisers.iter_mut()) {
            std::mem::swap(&mut new.state, &mut old.state);
            // The running high quality path stays with the running state; a
            // state switched to high quality takes the one prepared for it,
            // and one switched away hands its path to the outgoing chain,
            // which goes back to the control side to be dropped.
            if new.high_quality != new.state.has_high_quality() {
                new.state.swap_high_quality(&mut old.state);
            }
            new.state.set_range_db(new.range_db);
            new.state.set_inline(new.inline);
            new.state.set_high_quality(new.high_quality);
            old.state.freeze_from(&new.state);
            new.heard = old.heard;
        }
        for (new, old) in self.0.detectors.iter_mut().zip(live.0.detectors.iter_mut()) {
            std::mem::swap(new, old);
        }
        // The first reverb goes on as the first reverb, and so on. One that is
        // new starts silent, and one that is gone fades with the old chain.
        for (index, new) in self.0.spaces.iter_mut().enumerate() {
            let old = live.0.spaces.iter_mut().find(|old| {
                old.moved_to == NOT_MOVED && old.settings.kind() == new.settings.kind()
            });
            if let Some(old) = old {
                std::mem::swap(&mut new.state, &mut old.state);
                new.state.set(&new.settings);
                old.moved_to = index as u8;
            }
        }
        for (new, old) in self.0.tuners.iter_mut().zip(live.0.tuners.iter_mut()) {
            new.take_over(old);
        }
        // A plugin's dry path follows its node slot, wherever the plugin moved.
        for new in self.0.delays.iter_mut() {
            if let Some(old) = live.0.delays.iter_mut().find(|old| old.slot == new.slot) {
                std::mem::swap(new, old);
            }
        }
    }

    /// Runs Tune at stage `index` on an interleaved block. `key` is what the
    /// chain is to [`tune::scope`].
    fn run_tune(&mut self, index: usize, slot: u8, block: &mut [f32], key: u64) {
        let data = &mut *self.0;
        let Some(tuner) = data.tuners.get_mut(usize::from(slot)) else {
            return;
        };
        let peak = block.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
        let meter = &mut data.meters[index];
        meter.input = meter.input.max(peak);
        tuner.process(block);
        let frames = block.len() / 2;
        tune::scope::note(key, index, tuner.reading(), frames, data.sample_rate);
    }

    /// Runs the noise suppressor at stage `index` on an interleaved block.
    fn run_denoise(
        &mut self,
        index: usize,
        slot: u8,
        block: &mut [f32],
        left: &mut [f64],
        right: &mut [f64],
    ) {
        let data = &mut *self.0;
        let Some(denoiser) = data.denoisers.get_mut(usize::from(slot)) else {
            return;
        };
        let frames = block.len() / 2;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        deinterleave_to_f64(block, left, right);
        let meter = &mut data.meters[index];
        meter.input = meter.input.max(block_peak(left, right) as f32);
        let target = data.wet[index];
        let blend = (target < 1.0 || denoiser.heard < 1.0) && data.dry.len() >= frames * 2;
        let (dry_left, dry_right) = data.dry.split_at_mut(data.dry.len() / 2);
        if blend {
            // The voice the filter saw: in inline mode, held back as the wet is.
            denoiser.state.process_keeping_dry(
                left,
                right,
                &mut dry_left[..frames],
                &mut dry_right[..frames],
            );
        } else {
            denoiser.state.process(left, right);
        }
        meter.reduction_db = meter.reduction_db.max(denoiser.state.reduction_db());
        if blend {
            // It runs once per block, outside the crossfade: ramp the amount.
            let step = (target - denoiser.heard) / frames.max(1) as f64;
            let mut wet = denoiser.heard;
            for (index, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                wet += step;
                *l = dry_left[index] + (*l - dry_left[index]) * wet;
                *r = dry_right[index] + (*r - dry_right[index]) * wet;
            }
        }
        denoiser.heard = target;
        interleave_from_f64(left, right, block);
    }

    /// Runs the reverb, delay or doubler at stage `index` on an interleaved
    /// block. `voice` is the block as it was before the first of the ones
    /// next to each other. In a chain that is going out, `next` is the one its
    /// states moved to, which has already run on this block.
    fn run_space(
        &mut self,
        index: usize,
        slot: u8,
        block: &mut [f32],
        voice: &[f32],
        next: Option<&Self>,
    ) {
        let data = &mut *self.0;
        let Some(space) = data.spaces.get_mut(usize::from(slot)) else {
            return;
        };
        let meter = &mut data.meters[index];
        meter.input = block.iter().fold(meter.input, |peak, x| peak.max(x.abs()));
        match next.and_then(|next| next.0.spaces.get(usize::from(space.moved_to))) {
            Some(moved) => moved.state.add(block),
            None => space
                .state
                .run(block, space.parallel, voice, data.wet[index] as f32),
        }
    }

    /// Whether nothing in `range` changes the sound.
    fn is_idle(&self, range: std::ops::Range<usize>) -> bool {
        self.0.stages[range]
            .iter()
            .all(|stage| matches!(stage, Stage::Bypass))
    }

    /// Runs the plugin at stage `index` on an interleaved block, blending its
    /// latency-aligned input back in when it is set below full amount.
    fn run_plugin_stage(
        &mut self,
        index: usize,
        slot: u8,
        nodes: &mut [Option<Box<dyn PluginNode>>; MAX_EFFECTS],
        block: &mut [f32],
    ) {
        let data = &mut *self.0;
        let Some(dry) = data.delays.get_mut(usize::from(data.delay_of[index])) else {
            run_plugin(nodes, slot, block);
            return;
        };
        dry.push(block);
        let latency = run_plugin(nodes, slot, block);
        dry.blend(block, latency, data.wet[index]);
    }

    fn same_plugin_layout(&self, other: &Self) -> bool {
        self.0.count == other.0.count && self.plugin_layout().eq(other.plugin_layout())
    }

    /// A control-side rebuild starts with empty histories. Continue from the
    /// live chain's history instead, including when its settings changed: a
    /// filter restarted from silence needs many milliseconds to ring up, which
    /// is heard as a dip or thump on every slider or curve drag, and a reset
    /// envelope briefly lets the full level through (or mutes) the dynamics.
    fn preserve_history(&mut self, previous: &Self) {
        let count = self.0.count.min(previous.0.count);
        for index in 0..count {
            match (&mut self.0.stages[index], &previous.0.stages[index]) {
                (Stage::Filter(new_idx), Stage::Filter(old_idx)) => {
                    self.0.filters[usize::from(*new_idx)]
                        .keep_history(&previous.0.filters[usize::from(*old_idx)]);
                }
                (Stage::Pitch(new_idx), Stage::Pitch(old_idx)) => {
                    self.0.pitches[usize::from(*new_idx)]
                        .keep_history(&previous.0.pitches[usize::from(*old_idx)]);
                }
                (Stage::Saturate(new_idx), Stage::Saturate(old_idx)) => {
                    self.0.saturators[usize::from(*new_idx)]
                        .keep_history(&previous.0.saturators[usize::from(*old_idx)]);
                }
                (Stage::Character(new_idx), Stage::Character(old_idx)) => {
                    self.0.compressors[usize::from(*new_idx)]
                        .keep_history(&previous.0.compressors[usize::from(*old_idx)]);
                }
                (Stage::Eq(new_idx), Stage::Eq(old_idx)) => {
                    let new = &mut self.0.eqs[usize::from(*new_idx)];
                    let old = &previous.0.eqs[usize::from(*old_idx)];
                    for b in 0..usize::from(new.count.min(old.count)) {
                        let (band, old_band) = (&mut new.bands[b], &old.bands[b]);
                        if band.key.is_none() || band.key != old_band.key {
                            continue;
                        }
                        band.filter.keep_history(&old_band.filter);
                        // The new band starts at its static gain and retunes to
                        // the carried-over envelope on its first frame.
                        if let (Some(dynamic), Some(old_dyn)) =
                            (&mut band.dynamic, &old_band.dynamic)
                        {
                            dynamic.detector.z = old_dyn.detector.z;
                            dynamic.envelope = old_dyn.envelope;
                        }
                    }
                }
                (
                    Stage::Gate {
                        gain,
                        open,
                        envelope,
                        held,
                        voiced_left,
                        ..
                    },
                    Stage::Gate {
                        gain: old_gain,
                        open: old_open,
                        envelope: old_envelope,
                        held: old_held,
                        voiced_left: old_voiced,
                        ..
                    },
                ) => {
                    *gain = *old_gain;
                    *open = *old_open;
                    *envelope = *old_envelope;
                    *held = *old_held;
                    *voiced_left = *old_voiced;
                }
                (Stage::Compressor { envelope, .. }, Stage::Compressor { envelope: old, .. }) => {
                    *envelope = *old;
                }
                (Stage::Limiter { gain, .. }, Stage::Limiter { gain: old, .. }) => *gain = *old,
                _ => {}
            }
        }
    }

    /// Runs built-in stages `range` over planar `left`/`right` f64 buffers.
    fn process_segment_planar(
        &mut self,
        range: std::ops::Range<usize>,
        left: &mut [f64],
        right: &mut [f64],
        scope: Option<Scoped>,
    ) {
        let data = &mut *self.0;
        let frames = left.len();
        for index in range {
            let meter = &mut data.meters[index];
            let wet = data.wet[index];
            // Stages that run once never blend here; disabled ones have no amount.
            let blend = wet < 1.0
                && data.dry.len() >= frames * 2
                && !matches!(
                    data.stages[index],
                    Stage::Bypass
                        | Stage::Plugin(_)
                        | Stage::Denoise(_)
                        | Stage::Space(_)
                        | Stage::Tune(_)
                );
            let scope = scope.filter(|scope| scope.stage == index);
            if scope.is_some() {
                eq_scope::before(left, right);
            }
            let (dry_left, dry_right) = data.dry.split_at_mut(data.dry.len() / 2);
            if blend {
                dry_left[..frames].copy_from_slice(left);
                dry_right[..frames].copy_from_slice(right);
            }
            match &mut data.stages[index] {
                // Stages that run once are not part of a segment; an outgoing
                // chain's passes audio through while it fades.
                Stage::Bypass
                | Stage::Plugin(_)
                | Stage::Denoise(_)
                | Stage::Space(_)
                | Stage::Tune(_) => {
                    meter.input = meter.input.max(block_peak(left, right) as f32);
                }
                Stage::Gain(gain) => {
                    let g = *gain;
                    let mut peak = 0.0f64;
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        peak = peak.max(l.abs()).max(r.abs());
                        *l *= g;
                        *r *= g;
                    }
                    meter.input = meter.input.max(peak as f32);
                }
                Stage::Filter(fi) => {
                    meter.input = meter.input.max(block_peak(left, right) as f32);
                    data.filters[usize::from(*fi)].process_block(left, right);
                }
                Stage::Pitch(pi) => {
                    meter.input = meter.input.max(block_peak(left, right) as f32);
                    data.pitches[usize::from(*pi)].process(left, right);
                }
                Stage::Saturate(si) => {
                    meter.input = meter.input.max(block_peak(left, right) as f32);
                    data.saturators[usize::from(*si)].process(left, right);
                }
                Stage::Character(ci) => {
                    let (peak, reduction) = data.compressors[usize::from(*ci)].process(left, right);
                    meter.input = meter.input.max(peak);
                    meter.reduction_db = meter.reduction_db.max(reduction);
                }
                Stage::Eq(ei) => {
                    meter.input = meter.input.max(block_peak(left, right) as f32);
                    let eq = &mut data.eqs[usize::from(*ei)];
                    for band in &mut eq.bands[..usize::from(eq.count)] {
                        band.process_block(left, right);
                    }
                    if eq.gain != 1.0 {
                        for sample in left.iter_mut().chain(right.iter_mut()) {
                            *sample *= eq.gain;
                        }
                    }
                }
                Stage::Gate {
                    threshold,
                    attack,
                    release,
                    gain,
                    open,
                    envelope,
                    floor,
                    hold,
                    held,
                    voice,
                    grace,
                    voiced_left,
                } => {
                    let thresh = *threshold;
                    let close_thresh = thresh * 0.5;
                    let att = *attack;
                    let rel = *release;
                    let flr = *floor;
                    let hold_len = *hold;
                    let mut g = *gain;
                    let mut is_open = *open;
                    let mut env = *envelope;
                    let mut h = *held;
                    let mut in_peak = 0.0f64;
                    let mut min_gain = f64::INFINITY;
                    // A voice-aware gate opens only within `grace` frames of a
                    // frame that sounded like a voice; a plain one always may.
                    let aware = *voice != VoiceSource::Off;
                    let grace_len = *grace;
                    let mut voiced_for = *voiced_left;
                    let mut own = None;
                    match *voice {
                        VoiceSource::Off => {}
                        // The suppressor already ran on this block.
                        VoiceSource::Denoiser(slot) => {
                            if data
                                .denoisers
                                .get(usize::from(slot))
                                .is_some_and(|denoiser| denoiser.state.voice() >= VOICED)
                            {
                                voiced_for = grace_len;
                            }
                        }
                        VoiceSource::Own(slot) => own = data.detectors.get_mut(usize::from(slot)),
                    }
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        if let Some(detector) = own.as_deref_mut()
                            && detector.push((0.5 * (*l + *r)) as f32)
                            && detector.probability() >= VOICED
                        {
                            voiced_for = grace_len;
                        }
                        let voiced = !aware || voiced_for > 0;
                        voiced_for = voiced_for.saturating_sub(1);
                        let p = l.abs().max(r.abs());
                        in_peak = in_peak.max(p);
                        let detector = if p > env { att } else { rel };
                        env = p + detector * (env - p);
                        // 6 dB hysteresis prevents chatter near the threshold.
                        if env >= thresh && voiced {
                            is_open = true;
                            h = hold_len;
                        } else if env < close_thresh || !voiced {
                            if h > 0 {
                                h -= 1;
                            } else {
                                is_open = false;
                            }
                        }
                        let target = if is_open { 1.0 } else { flr };
                        let coeff = if target > g { att } else { rel };
                        g = target + coeff * (g - target);
                        min_gain = min_gain.min(g);
                        *l *= g;
                        *r *= g;
                    }
                    *gain = g;
                    *open = is_open;
                    *envelope = env;
                    *held = h;
                    *voiced_left = voiced_for;
                    meter.input = meter.input.max(in_peak as f32);
                    if min_gain < f64::INFINITY {
                        let reduction = (-20.0 * min_gain.max(1e-5).log10()) as f32;
                        meter.reduction_db = meter.reduction_db.max(reduction);
                    }
                }
                Stage::Compressor {
                    threshold_db,
                    slope,
                    attack,
                    release,
                    envelope,
                    makeup,
                    knee_half,
                    inv_2knee,
                    knee_low_lin,
                    mix,
                    dry,
                    unity_gain,
                } => {
                    let t_db = *threshold_db;
                    let slp = *slope;
                    let att = *attack;
                    let rel = *release;
                    let mk = *makeup;
                    let kh = *knee_half;
                    let i2k = *inv_2knee;
                    let low_lin = *knee_low_lin;
                    let mx = *mix;
                    let dr = *dry;
                    let unity = *unity_gain;
                    let mut env = *envelope;
                    let mut in_peak = 0.0f64;
                    let mut max_red = 0.0f64;
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        let p = l.abs().max(r.abs());
                        in_peak = in_peak.max(p);
                        let coeff = if p > env { att } else { rel };
                        env = p + coeff * (env - p);
                        let g = if env <= low_lin {
                            unity
                        } else {
                            let over = fast_db_f64(env.max(1e-12)) - t_db;
                            let reduction = if kh > 0.0 && over.abs() <= kh {
                                let x = over + kh;
                                slp * (x * x) * i2k
                            } else if over > 0.0 {
                                slp * over
                            } else {
                                0.0
                            };
                            max_red = max_red.max(-reduction);
                            let wet = fast_pow10_f64(reduction * 0.05) * mk;
                            dr + mx * wet
                        };
                        *l *= g;
                        *r *= g;
                    }
                    *envelope = env;
                    meter.input = meter.input.max(in_peak as f32);
                    meter.reduction_db = meter.reduction_db.max(max_red as f32);
                }
                Stage::Limiter {
                    ceiling,
                    release,
                    gain,
                    drive,
                } => {
                    let ceil = *ceiling;
                    let rel = *release;
                    let drv = *drive;
                    let mut g = *gain;
                    let mut in_peak = 0.0f64;
                    let mut min_gain = f64::INFINITY;
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        let p = l.abs().max(r.abs());
                        in_peak = in_peak.max(p);
                        let driven = p * drv;
                        let target = if driven > ceil { ceil / driven } else { 1.0 };
                        g = if target < g {
                            target
                        } else {
                            target + rel * (g - target)
                        };
                        min_gain = min_gain.min(g);
                        let total = g * drv;
                        *l *= total;
                        *r *= total;
                    }
                    *gain = g;
                    meter.input = meter.input.max(in_peak as f32);
                    if min_gain < f64::INFINITY {
                        let reduction = (-20.0 * min_gain.max(1e-12).log10()) as f32;
                        meter.reduction_db = meter.reduction_db.max(reduction);
                    }
                }
            }
            if blend {
                for (index, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                    *l = dry_left[index] + (*l - dry_left[index]) * wet;
                    *r = dry_right[index] + (*r - dry_right[index]) * wet;
                }
            }
            if let Some(scope) = scope {
                eq_scope::after(left, right, scope.rate);
                if let Stage::Eq(ei) = data.stages[index] {
                    let eq = &data.eqs[usize::from(ei)];
                    for (at, band) in eq.bands[..usize::from(eq.count)].iter().enumerate() {
                        eq_scope::band(at, band.moved_db());
                    }
                }
            }
        }
    }

    /// Hands what each stage did to the editors and starts counting afresh.
    fn report(&mut self, telemetry: &Telemetry) {
        for index in 0..self.0.count {
            let meter = std::mem::take(&mut self.0.meters[index]);
            telemetry.note(index, meter.input, meter.reduction_db);
            if let Stage::Eq(ei) = self.0.stages[index] {
                let eq = &self.0.eqs[usize::from(ei)];
                for (band, slot) in eq.bands[..usize::from(eq.count)].iter().enumerate() {
                    telemetry.set_band(index, band, slot.moved_db());
                }
            }
        }
    }

    /// End of the run of built-in stages starting at `start`: the next stage
    /// that runs once per block (a plugin, a noise suppressor, Tune, or a
    /// reverb, delay or doubler).
    fn segment_end(&self, start: usize) -> usize {
        self.0.stages[start..self.0.count]
            .iter()
            .position(|stage| {
                matches!(
                    stage,
                    Stage::Plugin(_) | Stage::Denoise(_) | Stage::Space(_) | Stage::Tune(_)
                )
            })
            .map_or(self.0.count, |offset| start + offset)
    }
}

/// De-interleaves stereo `f32` into planar `f64`, sanitizing non-finite values.
#[inline]
fn deinterleave_to_f64(block: &[f32], left: &mut [f64], right: &mut [f64]) {
    for ((frame, l), r) in block
        .as_chunks::<2>()
        .0
        .iter()
        .zip(left.iter_mut())
        .zip(right.iter_mut())
    {
        *l = if frame[0].is_finite() {
            f64::from(frame[0])
        } else {
            0.0
        };
        *r = if frame[1].is_finite() {
            f64::from(frame[1])
        } else {
            0.0
        };
    }
}

/// Re-interleaves planar `f64` into stereo `f32`, clamping non-finite/huge values.
#[inline]
fn interleave_from_f64(left: &[f64], right: &[f64], block: &mut [f32]) {
    for ((frame, &l), &r) in block.as_chunks_mut::<2>().0.iter_mut().zip(left).zip(right) {
        frame[0] = if l.is_finite() {
            l.clamp(-1e12, 1e12) as f32
        } else {
            0.0
        };
        frame[1] = if r.is_finite() {
            r.clamp(-1e12, 1e12) as f32
        } else {
            0.0
        };
    }
}

/// A hosted plugin instance prepared for the audio thread.
pub trait PluginNode: Send {
    /// Processes interleaved stereo in place. Called on the audio thread with
    /// at most [`MAX_BLOCK_FRAMES`] frames; must not allocate, lock or block.
    fn process(&mut self, stereo: &mut [f32]);

    /// Frames the output trails the input, as last reported. Read on the audio
    /// thread after each block to line up the dry share of a plugin set below
    /// full amount; must be cheap and lock-free.
    fn latency(&self) -> u32 {
        0
    }
}

/// Where the monitor hears the microphone from (roadmap L3). The stream
/// output always hears the whole chain; this changes the monitor alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonitorTap {
    /// After every effect: the monitor hears what the stream hears.
    #[default]
    FullChain,
    /// Before the first effect that adds delay (a plugin that reports
    /// latency): the effects before it, none from it on. With no such effect
    /// it is the whole chain.
    SkipSlow,
    /// The microphone before any effect.
    MicOnly,
}

impl MonitorTap {
    /// For an atomic word shared with the audio thread.
    pub fn to_bits(self) -> u32 {
        match self {
            Self::FullChain => 0,
            Self::SkipSlow => 1,
            Self::MicOnly => 2,
        }
    }

    pub fn from_bits(bits: u32) -> Self {
        match bits {
            1 => Self::SkipSlow,
            2 => Self::MicOnly,
            _ => Self::FullChain,
        }
    }
}

/// Something the audio thread no longer needs and must not free itself.
pub enum Retired {
    Node(Box<dyn PluginNode>),
    Other(Box<dyn Send>),
}

/// What happens to one plugin slot when an update is applied.
#[derive(Default)]
pub enum SlotChange {
    #[default]
    Keep,
    Set(Box<dyn PluginNode>),
    Clear,
}

/// A prepared chain plus plugin node changes, applied together.
pub struct ChainUpdate {
    pub chain: PreparedChain,
    pub slots: [SlotChange; MAX_EFFECTS],
}

impl From<PreparedChain> for ChainUpdate {
    fn from(chain: PreparedChain) -> Self {
        Self {
            chain,
            slots: Default::default(),
        }
    }
}

/// Pre-allocated planar f64 scratch buffers for block-oriented DSP.
struct Scratch {
    stereo: Vec<f32>,
    left: Box<[f64; MAX_BLOCK_FRAMES]>,
    right: Box<[f64; MAX_BLOCK_FRAMES]>,
    fade_left: Box<[f64; MAX_BLOCK_FRAMES]>,
    fade_right: Box<[f64; MAX_BLOCK_FRAMES]>,
    /// The block before the first of the reverbs, delays and doublers next to
    /// each other.
    voice: Box<[f32]>,
}

impl Scratch {
    fn new() -> Self {
        Self {
            stereo: vec![0.0; MAX_BLOCK_FRAMES * 2],
            left: Box::new([0.0; MAX_BLOCK_FRAMES]),
            right: Box::new([0.0; MAX_BLOCK_FRAMES]),
            fade_left: Box::new([0.0; MAX_BLOCK_FRAMES]),
            fade_right: Box::new([0.0; MAX_BLOCK_FRAMES]),
            voice: touched(MAX_BLOCK_FRAMES * 2),
        }
    }
}

/// Crossfades old and new states over 5 ms. Queued updates wait until the fade
/// finishes, bounding audio work to two chains even during a burst of edits.
///
/// When the plugin layout is unchanged, each built-in segment fades on its own
/// and every plugin still runs exactly once per block. When plugins are added,
/// removed or moved, the outgoing chain fades out with its plugin stages passed
/// through, because a plugin instance cannot run twice on different inputs.
pub struct ChainProcessor {
    active: PreparedChain,
    previous: PreparedChain,
    remaining: u32,
    fade_frames: u32,
    nodes: [Option<Box<dyn PluginNode>>; MAX_EFFECTS],
    scratch: Scratch,
    retired: Option<Producer<Retired>>,
    /// Retired items that did not fit the return queue and were leaked rather
    /// than freed on the audio thread.
    leaked: u64,
    analysis: Option<AnalysisTap>,
    /// Which chain this is to [`eq_scope`]; 0 for one that is never shown.
    scope: u64,
    sample_rate: u32,
    /// The first stage that runs; the sound had those before it already.
    from: usize,
    /// Runs the user's own branch from where it leaves the chain, while
    /// `heard_on`. The microphone's chain always has one, so none is made on
    /// the audio thread; elsewhere there is no monitor to hear it.
    heard: Option<Box<ChainProcessor>>,
    heard_on: bool,
}

/// The effect whose sound goes to [`eq_scope`].
#[derive(Clone, Copy)]
struct Scoped {
    stage: usize,
    rate: u32,
}

impl ChainProcessor {
    pub fn new(mut chain: PreparedChain, sample_rate: u32) -> Self {
        let heard = chain.0.heard.take();
        let heard_on = heard.is_some();
        Self {
            heard: heard.map(|heard| Box::new(Self::alone(heard, sample_rate))),
            heard_on,
            ..Self::alone(chain, sample_rate)
        }
    }

    fn alone(chain: PreparedChain, sample_rate: u32) -> Self {
        Self {
            previous: chain.clone(),
            active: chain,
            remaining: 0,
            fade_frames: (sample_rate * FADE_MS / 1000).max(1),
            nodes: Default::default(),
            scratch: Scratch::new(),
            retired: None,
            leaked: 0,
            analysis: None,
            scope: 0,
            sample_rate,
            from: 0,
            heard: None,
            heard_on: false,
        }
    }

    /// Lets the editors look at this chain's equalizers under `key`.
    pub fn with_scope(mut self, key: u64) -> Self {
        self.scope = key;
        if key == eq_scope::MIC {
            let heard = self.heard.get_or_insert_with(|| {
                Box::new(Self::alone(self.active.clone(), self.sample_rate))
            });
            heard.scope = tune::scope::HEARD;
        }
        self
    }

    fn scoped(&self) -> Option<Scoped> {
        eq_scope::wanted(self.scope).map(|stage| Scoped {
            stage,
            rate: self.sample_rate,
        })
    }

    /// Feeds the editors' spectrum analyzer and meters.
    pub fn with_analysis(mut self, tap: AnalysisTap) -> Self {
        self.analysis = Some(tap);
        self
    }

    /// Where replaced plugin nodes go. Without one, they are dropped in place,
    /// which is only acceptable off the audio thread (tests, shutdown).
    pub fn with_retired(mut self, retired: Producer<Retired>) -> Self {
        self.retired = Some(retired);
        self
    }

    pub fn can_update(&self) -> bool {
        self.remaining == 0
    }

    pub fn leaked(&self) -> u64 {
        self.leaked
    }

    pub fn replace(&mut self, chain: PreparedChain) {
        self.apply(chain.into());
    }

    pub fn apply(&mut self, mut update: ChainUpdate) {
        let heard = update.chain.0.heard.take();
        self.heard_on = heard.is_some() && self.heard.is_some();
        if let Some(chain) = heard {
            let old = match &mut self.heard {
                Some(branch) => branch.put_in(chain.into()),
                None => chain,
            };
            self.retire(Retired::Other(old.0));
        }
        let old = self.put_in(update);
        self.retire(Retired::Other(old.0));
    }

    /// Goes over to a new chain, and gives back the one before the last.
    fn put_in(&mut self, mut update: ChainUpdate) -> PreparedChain {
        update.chain.adopt_denoisers(&mut self.active);
        // With the same topology, an edit to one effect must not restart every
        // filter or dynamics envelope elsewhere in the chain. Copy here, on
        // the audio thread, so the histories include the latest input block.
        if update.chain.same_plugin_layout(&self.active) {
            update.chain.preserve_history(&self.active);
        }
        for (index, change) in update.slots.into_iter().enumerate() {
            let old = match change {
                SlotChange::Keep => continue,
                SlotChange::Set(node) => self.nodes[index].replace(node),
                SlotChange::Clear => self.nodes[index].take(),
            };
            if let Some(node) = old {
                self.retire(Retired::Node(node));
            }
        }
        let old = std::mem::replace(
            &mut self.previous,
            std::mem::replace(&mut self.active, update.chain),
        );
        self.remaining = self.fade_frames;
        old
    }

    /// Hands something back to the control side instead of freeing it here.
    pub fn retire(&mut self, item: Retired) {
        match &mut self.retired {
            Some(queue) => {
                if let Err(rtrb::PushError::Full(item)) = queue.push(item) {
                    self.leaked += 1;
                    std::mem::forget(item);
                }
            }
            None => drop(item),
        }
    }

    pub fn process(&mut self, stereo: &mut [f32]) {
        self.process_tapped(stereo, None);
    }

    /// Processes `stereo` like [`ChainProcessor::process`] and copies what the
    /// monitor hears at `tap` into `early` (at least as long as `stereo`).
    /// Returns `false`, leaving `early` alone, when that is the processed
    /// block itself: for [`MonitorTap::FullChain`], and for
    /// [`MonitorTap::SkipSlow`] when no effect adds delay. `None` is no
    /// monitor at all.
    ///
    /// While Tune has two versions, `early` gets the quick one: the chain up
    /// to Tune (for `SkipSlow`, up to the first slow effect before it), and
    /// from there the user's own branch.
    pub fn process_with_monitor(
        &mut self,
        stereo: &mut [f32],
        tap: Option<MonitorTap>,
        early: &mut [f32],
    ) -> bool {
        let Some(tap) = tap else {
            self.process(stereo);
            return false;
        };
        let early = &mut early[..stereo.len()];
        if self.heard_on
            && tap != MonitorTap::MicOnly
            && let Some(mut leaves) = self.careful_stage()
            && let Some(mut heard) = self.heard.take()
        {
            if tap == MonitorTap::SkipSlow {
                leaves = leaves.min(self.first_slow_stage().unwrap_or(leaves));
            }
            self.process_tapped(stereo, Some((leaves, early)));
            heard.from = leaves;
            heard.process(early);
            self.heard = Some(heard);
            return true;
        }
        match tap {
            MonitorTap::FullChain => {
                self.process(stereo);
                false
            }
            MonitorTap::MicOnly => {
                early.copy_from_slice(stereo);
                self.process(stereo);
                true
            }
            MonitorTap::SkipSlow => match self.first_slow_stage() {
                Some(stage) => {
                    self.process_tapped(stereo, Some((stage, early)));
                    true
                }
                None => {
                    self.process(stereo);
                    false
                }
            },
        }
    }

    /// The high quality path of the live chain's first noise suppressor in
    /// high quality mode, to see whether the model plays.
    pub fn high_quality_path(&self) -> Option<&crate::denoise::deep::HighQuality> {
        self.active
            .0
            .denoisers
            .iter()
            .filter(|denoiser| denoiser.high_quality)
            .find_map(|denoiser| denoiser.state.high_quality_path())
    }

    /// The first Tune of the live chain with a careful version for others.
    fn careful_stage(&self) -> Option<usize> {
        let data = &self.active.0;
        data.stages[..data.count].iter().position(|stage| {
            matches!(stage, Stage::Tune(slot)
                if data.tuners.get(usize::from(*slot)).is_some_and(Tuner::is_careful))
        })
    }

    /// The first stage of the live chain that adds delay: a plugin whose
    /// node reports latency, a pitch change, or noise suppression in inline or
    /// high quality mode. Tune is not one: a singer has to hear it.
    pub fn first_slow_stage(&self) -> Option<usize> {
        let data = &self.active.0;
        data.stages[..data.count]
            .iter()
            .position(|stage| match stage {
                Stage::Plugin(slot) => self
                    .nodes
                    .get(usize::from(*slot))
                    .and_then(Option::as_ref)
                    .is_some_and(|node| node.latency() > 0),
                Stage::Denoise(slot) => data
                    .denoisers
                    .get(usize::from(*slot))
                    .is_some_and(DenoiseSlot::delays),
                Stage::Pitch(_) => true,
                _ => false,
            })
    }

    /// `early` is `(stage, buffer)`: the block is copied into the buffer just
    /// before the active chain runs that stage.
    fn process_tapped(&mut self, stereo: &mut [f32], mut early: Option<(usize, &mut [f32])>) {
        if let Some(tap) = &mut self.analysis {
            tap.input(stereo);
        }
        const BLOCK: usize = MAX_BLOCK_FRAMES * 2;
        for (index, block) in stereo.chunks_mut(BLOCK).enumerate() {
            let at = index * BLOCK;
            let tap = early
                .as_mut()
                .map(|(stage, buffer)| (*stage, &mut buffer[at..at + block.len()]));
            self.process_block(block, tap);
        }
        if let Some(tap) = &mut self.analysis {
            tap.output(stereo);
            self.active.report(tap.telemetry());
        }
    }

    fn process_block(&mut self, block: &mut [f32], early: Option<(usize, &mut [f32])>) {
        let frames = (block.len() / 2) as u32;
        let scope = self.scoped();
        if self.remaining == 0 {
            run(
                &mut self.active,
                self.from,
                Some(&mut self.nodes),
                &mut self.scratch.left,
                &mut self.scratch.right,
                &mut self.scratch.voice,
                block,
                early,
                scope,
                self.scope,
                None,
            );
        } else if self.active.same_plugin_layout(&self.previous) {
            self.fade_segments(block, early);
        } else {
            let old = &mut self.scratch.stereo[..block.len()];
            old.copy_from_slice(block);
            // The monitor's early copy comes from the incoming chain alone:
            // the outgoing one passes its plugins through. The incoming one
            // runs first, because the outgoing one adds the tails that moved
            // there: both fade with the same tail, so none is cut.
            run(
                &mut self.active,
                self.from,
                Some(&mut self.nodes),
                &mut self.scratch.left,
                &mut self.scratch.right,
                &mut self.scratch.voice,
                block,
                early,
                scope,
                self.scope,
                None,
            );
            run(
                &mut self.previous,
                self.from,
                None,
                &mut self.scratch.left,
                &mut self.scratch.right,
                &mut self.scratch.voice,
                old,
                None,
                None,
                0,
                Some(&self.active),
            );
            for (index, (new, old)) in block
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(self.scratch.stereo.as_chunks::<2>().0)
                .enumerate()
            {
                let mix = fade_mix(self.remaining, index as u32, self.fade_frames);
                *new = [
                    old[0] + (new[0] - old[0]) * mix,
                    old[1] + (new[1] - old[1]) * mix,
                ];
            }
        }
        self.remaining = self.remaining.saturating_sub(frames);
    }

    /// Fades each built-in segment separately; plugin stages run once.
    fn fade_segments(&mut self, block: &mut [f32], mut early: Option<(usize, &mut [f32])>) {
        let frames = block.len() / 2;
        let fade_count = frames.min(self.remaining as usize);
        let scope = self.scoped();
        let mut start = self.from;
        let mut kept_voice = false;
        while start < self.active.0.count {
            take_early(&mut early, start, block);
            if let Stage::Space(slot) = self.active.0.stages[start] {
                let voice = &mut self.scratch.voice[..block.len()];
                if !kept_voice {
                    voice.copy_from_slice(block);
                    kept_voice = true;
                }
                self.active.run_space(start, slot, block, voice, None);
                start += 1;
                continue;
            }
            match self.active.0.stages[start] {
                Stage::Plugin(slot) => {
                    self.active
                        .run_plugin_stage(start, slot, &mut self.nodes, block);
                    kept_voice = false;
                    start += 1;
                    continue;
                }
                Stage::Denoise(slot) => {
                    self.active.run_denoise(
                        start,
                        slot,
                        block,
                        &mut self.scratch.left[..],
                        &mut self.scratch.right[..],
                    );
                    kept_voice = false;
                    start += 1;
                    continue;
                }
                Stage::Tune(slot) => {
                    self.active.run_tune(start, slot, block, self.scope);
                    kept_voice = false;
                    start += 1;
                    continue;
                }
                _ => {}
            }
            let end = self.active.segment_end(start);
            kept_voice &= self.active.is_idle(start..end) && self.previous.is_idle(start..end);
            let left = &mut self.scratch.left[..frames];
            let right = &mut self.scratch.right[..frames];
            deinterleave_to_f64(block, left, right);
            if fade_count > 0 {
                let fade_l = &mut self.scratch.fade_left[..fade_count];
                let fade_r = &mut self.scratch.fade_right[..fade_count];
                fade_l.copy_from_slice(&left[..fade_count]);
                fade_r.copy_from_slice(&right[..fade_count]);
                self.previous
                    .process_segment_planar(start..end, fade_l, fade_r, None);
                self.active
                    .process_segment_planar(start..end, left, right, scope);
                for index in 0..fade_count {
                    let mix = f64::from(fade_mix(self.remaining, index as u32, self.fade_frames));
                    left[index] = fade_l[index] + (left[index] - fade_l[index]) * mix;
                    right[index] = fade_r[index] + (right[index] - fade_r[index]) * mix;
                }
            } else {
                self.active
                    .process_segment_planar(start..end, left, right, scope);
            }
            interleave_from_f64(left, right, block);
            start = end;
        }
        take_early(&mut early, usize::MAX, block);
    }
}

/// Copies `block` into the monitor's early buffer when the chain is about to
/// run `stage`, the one it taps before, and only once. `usize::MAX` takes
/// it whatever the stage: after the last one, when the stage was not reached.
#[inline]
fn take_early(early: &mut Option<(usize, &mut [f32])>, stage: usize, block: &[f32]) {
    if early
        .as_ref()
        .is_some_and(|(at, _)| *at == stage || stage == usize::MAX)
        && let Some((_, buffer)) = early.take()
    {
        buffer.copy_from_slice(block);
    }
}

/// Mix factor for frame `index` of a block that starts with `remaining` fade
/// frames left: 0 is all old chain, 1 is all new chain.
fn fade_mix(remaining: u32, index: u32, fade_frames: u32) -> f32 {
    match remaining.checked_sub(index) {
        Some(left) if left > 0 => 1.0 - (left - 1) as f32 / fade_frames as f32,
        _ => 1.0,
    }
}

/// Without `nodes` the plugins and Tune pass the audio through. `key` is what
/// the chain is to the editors' live displays. `next` is given for a chain that
/// is going out: see [`PreparedChain::run_space`].
#[allow(clippy::too_many_arguments)]
fn run(
    chain: &mut PreparedChain,
    from: usize,
    mut nodes: Option<&mut [Option<Box<dyn PluginNode>>; MAX_EFFECTS]>,
    scratch_left: &mut [f64; MAX_BLOCK_FRAMES],
    scratch_right: &mut [f64; MAX_BLOCK_FRAMES],
    voice: &mut [f32],
    block: &mut [f32],
    mut early: Option<(usize, &mut [f32])>,
    scope: Option<Scoped>,
    key: u64,
    next: Option<&PreparedChain>,
) {
    let frames = block.len() / 2;
    let voice = &mut voice[..block.len()];
    let mut kept_voice = false;
    let mut start = from;
    while start < chain.0.count {
        take_early(&mut early, start, block);
        match chain.0.stages[start] {
            Stage::Plugin(slot) => {
                if let Some(nodes) = nodes.as_deref_mut() {
                    chain.run_plugin_stage(start, slot, nodes, block);
                }
                kept_voice = false;
                start += 1;
                continue;
            }
            // An outgoing chain runs a frozen copy of the filter its
            // suppressor had when it moved to the new chain.
            Stage::Denoise(slot) => {
                chain.run_denoise(start, slot, block, scratch_left, scratch_right);
                kept_voice = false;
                start += 1;
                continue;
            }
            Stage::Space(slot) => {
                if !kept_voice {
                    voice.copy_from_slice(block);
                    kept_voice = true;
                }
                chain.run_space(start, slot, block, voice, next);
                start += 1;
                continue;
            }
            // Its running state has moved to the new chain.
            Stage::Tune(slot) => {
                if nodes.is_some() {
                    chain.run_tune(start, slot, block, key);
                }
                kept_voice = false;
                start += 1;
                continue;
            }
            _ => {}
        }
        let end = chain.segment_end(start);
        kept_voice &= chain.is_idle(start..end);
        let left = &mut scratch_left[..frames];
        let right = &mut scratch_right[..frames];
        deinterleave_to_f64(block, left, right);
        chain.process_segment_planar(start..end, left, right, scope);
        interleave_from_f64(left, right, block);
        start = end;
    }
    take_early(&mut early, usize::MAX, block);
}

/// Runs the node in `slot`, if any, and returns the latency it reports.
fn run_plugin(
    nodes: &mut [Option<Box<dyn PluginNode>>; MAX_EFFECTS],
    slot: u8,
    block: &mut [f32],
) -> usize {
    let Some(node) = nodes.get_mut(usize::from(slot)).and_then(Option::as_mut) else {
        return 0;
    };
    node.process(block);
    // A misbehaving plugin must not poison the stages after it.
    for sample in block.iter_mut() {
        if !sample.is_finite() {
            *sample = 0.0;
        }
    }
    node.latency() as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pitch_change_adds_its_delay_and_none_at_rest() {
        let mut config = chain(EffectKind::Pitch);
        assert_eq!(config.effect_latency_samples(48_000), 0);
        let mut data = [0.25f32; 64];
        run(&config, &mut data);
        assert_eq!(data, [0.25; 64], "0 semitones changes nothing");
        config.effects[0].semitones = -12.0;
        assert_eq!(config.effect_latency_samples(48_000), 480);
        let processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        assert_eq!(processor.first_slow_stage(), Some(0));
        config.effects[0].semitones = 25.0;
        assert!(config.validate().is_err());
    }

    fn tuned(amount: f32) -> ChainConfig {
        let mut config = chain(EffectKind::Tune);
        config.effects[0].mix = amount;
        config.effects[0].tune = Some(TuneConfig::default());
        config
    }

    #[test]
    fn tune_corrects_less_instead_of_blending_and_the_singer_hears_it() {
        // The stand-in turns the voice around by the amount it is told.
        let mut processor = ChainProcessor::new(tuned(50.0).prepare(48_000).unwrap(), 48_000);
        let mut data = [0.5f32; 64];
        processor.process(&mut data);
        assert_eq!(
            data, [-0.25; 64],
            "a blend with the untouched voice gives 0.125"
        );
        assert_eq!(processor.first_slow_stage(), None);
        assert_eq!(tuned(100.0).effect_latency_samples(48_000), 6);
        let mut off = tuned(100.0);
        off.effects[0].enabled = false;
        assert_eq!(off.effect_latency_samples(48_000), 0);
    }

    #[test]
    fn an_edit_never_restarts_tune() {
        let mut processor = ChainProcessor::new(tuned(100.0).prepare(48_000).unwrap(), 48_000);
        for block in 1..=40 {
            if processor.can_update() {
                // A knob of its own, and now and then another effect before it.
                let mut edit = tuned(block as f32);
                if block % 3 == 0 {
                    edit.effects.insert(0, EffectConfig::default());
                }
                processor.replace(edit.prepare(48_000).unwrap());
            }
            processor.process(&mut [0.1; 128]);
            assert_eq!(processor.active.0.tuners[0].reading().note, block);
        }
    }

    #[test]
    fn tune_settings_are_checked_and_left_out_elsewhere() {
        let mut config = tuned(100.0);
        assert!(config.validate().is_ok());
        let text = serde_json::to_string(&config).unwrap();
        assert!(text.contains(r#""kind":"tune""#) && text.contains(r#""speedMs":12.0"#));
        assert_eq!(serde_json::from_str::<ChainConfig>(&text).unwrap(), config);
        assert!(
            !serde_json::to_string(&chain(EffectKind::Gain))
                .unwrap()
                .contains("tune")
        );
        for bad in [
            TuneConfig {
                speed_ms: f32::NAN,
                ..Default::default()
            },
            TuneConfig {
                speed_ms: 201.0,
                ..Default::default()
            },
            TuneConfig {
                tonic: 12,
                ..Default::default()
            },
            TuneConfig {
                notes: 0x1000,
                ..Default::default()
            },
        ] {
            config.effects[0].tune = Some(bad);
            assert!(config.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_tune_display_gets_points_only_while_someone_looks() {
        let key = 77;
        let mut processor =
            ChainProcessor::new(tuned(100.0).prepare(48_000).unwrap(), 48_000).with_scope(key);
        let mut second = || {
            for _ in 0..100 {
                processor.process(&mut [0.1; 960]);
            }
        };
        second();
        let (points, at) = tune::scope::read(key, 0, None);
        assert!(points.is_empty(), "nobody looked yet");
        second();
        let (points, at) = tune::scope::read(key, 0, Some(at));
        assert_eq!(points.len(), 33);
        assert!(
            points
                .iter()
                .all(|p| p.state == tune::TUNED && p.heard == 57.0)
        );
        // Not asked again: about a second more, then nothing.
        second();
        second();
        second();
        let (points, _) = tune::scope::read(key, 0, Some(at));
        assert_eq!(points.len(), 34);
    }

    /// Moving the pitch while talking: no gap and no jump.
    #[test]
    fn dragging_the_pitch_keeps_the_sound_going() {
        let mut config = chain(EffectKind::Pitch);
        config.effects[0].semitones = 1.0;
        let mut processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        let tone = |i: usize| (i as f32 * std::f32::consts::TAU * 150.0 / 48_000.0).sin() * 0.5;
        let mut at = 0;
        for step in 0..60 {
            if step > 10 && processor.can_update() {
                config.effects[0].semitones = (step % 12) as f32 + 1.0;
                processor.replace(config.prepare(48_000).unwrap());
            }
            let mut block: Vec<f32> = (at..at + 480).flat_map(|i| [tone(i); 2]).collect();
            at += 480;
            processor.process(&mut block);
            let peak = block.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(step < 5 || peak > 0.3, "a gap at step {step}: {peak}");
            assert!(peak < 0.7);
        }
    }

    fn chain(kind: EffectKind) -> ChainConfig {
        ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind,
                ..Default::default()
            }],
        }
    }
    fn run(config: &ChainConfig, data: &mut [f32]) {
        ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000).process(data);
    }

    /// Interleaved stereo pink noise (a fan), the same on both sides.
    #[allow(clippy::excessive_precision)]
    fn stereo_noise(frames: usize) -> Vec<f32> {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut b = [0.0f32; 7];
        let mut out = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let w = (state >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0;
            b[0] = 0.99886 * b[0] + w * 0.0555179;
            b[1] = 0.99332 * b[1] + w * 0.0750759;
            b[2] = 0.96900 * b[2] + w * 0.1538520;
            b[3] = 0.86650 * b[3] + w * 0.3104856;
            b[4] = 0.55000 * b[4] + w * 0.5329522;
            b[5] = -0.7616 * b[5] - w * 0.0168980;
            let pink = b[..6].iter().sum::<f32>() + b[6] + w * 0.5362;
            b[6] = w * 0.115926;
            let sample = pink * 0.11 * 0.05;
            out.extend([sample, sample]);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn editing_the_chain_keeps_noise_suppression_running() {
        let config = chain(EffectKind::NoiseSuppression);
        let prepared = config.prepare(48_000).unwrap();
        // The same chain twice: one is edited, the other left alone.
        let mut edited = ChainProcessor::new(prepared.clone(), 48_000);
        let mut untouched = ChainProcessor::new(prepared, 48_000);
        let input = stereo_noise(48_000 * 3);

        // A range edit (same layout), then a gain added in front (a new
        // layout). Each update is a freshly prepared chain; the running
        // suppressor must carry on, so the two outputs stay the same apart
        // from the 5 ms fades.
        let mut range = config.clone();
        range.effects[0].range_db = -95.0;
        let mut grown = range.clone();
        grown.effects.insert(
            0,
            EffectConfig {
                kind: EffectKind::Gain,
                ..Default::default()
            },
        );
        let mut settled = 0.0;
        for (index, block) in input.chunks(960).enumerate() {
            match index {
                100 => edited.replace(range.prepare(48_000).unwrap()),
                120 => {
                    assert!(edited.can_update());
                    edited.replace(grown.prepare(48_000).unwrap());
                }
                _ => {}
            }
            let (mut a, mut b) = (block.to_vec(), block.to_vec());
            edited.process(&mut a);
            untouched.process(&mut b);
            if index == 99 {
                settled = rms(&b);
                assert!(rms(block) / settled > 5.0, "settled and suppressing");
            }
            if index >= 100 {
                let difference: Vec<f32> = a.iter().zip(&b).map(|(x, y)| x - y).collect();
                let off = rms(&difference) / settled;
                assert!(
                    off < 0.3,
                    "block {index}: {off:.2} of the noise floor apart"
                );
            }
        }
    }

    #[test]
    fn a_chain_can_hold_a_noise_suppressor_in_every_slot() {
        let config = ChainConfig {
            bypassed: false,
            effects: vec![
                EffectConfig {
                    kind: EffectKind::NoiseSuppression,
                    range_db: -24.0,
                    ..Default::default()
                };
                MAX_EFFECTS
            ],
        };
        assert!(config.prepare(48_000).is_ok());
    }

    #[test]
    fn inline_noise_suppression_reports_its_delay() {
        let mut config = chain(EffectKind::NoiseSuppression);
        assert_eq!(
            config.effect_latency_samples(48_000),
            0,
            "no delay by default"
        );
        config.effects[0].inline = true;
        assert_eq!(config.effect_latency_samples(48_000), 960);
        assert_eq!(
            config.effect_latency_samples(96_000),
            crate::denoise::inline_delay_samples(96_000)
        );
        config.effects.push(config.effects[0].clone());
        assert_eq!(
            config.effect_latency_samples(48_000),
            1920,
            "each one adds its own"
        );
        config.effects[1].enabled = false;
        assert_eq!(
            config.effect_latency_samples(48_000),
            960,
            "a bypassed one adds none"
        );
        config.bypassed = true;
        assert_eq!(config.effect_latency_samples(48_000), 0);
        // Inline means nothing to other effects.
        let mut gate = chain(EffectKind::Gate);
        gate.effects[0].inline = true;
        assert_eq!(gate.effect_latency_samples(48_000), 0);
    }

    #[test]
    fn high_quality_noise_suppression_reports_its_delay() {
        let mut config = chain(EffectKind::NoiseSuppression);
        config.effects[0].high_quality = true;
        assert_eq!(config.effect_latency_samples(48_000), 2_640, "55 ms");
        // It wins over inline mode, which a chain may still carry.
        config.effects[0].inline = true;
        assert_eq!(config.effect_latency_samples(48_000), 2_640);
        assert_eq!(
            config.effect_latency_samples(44_100),
            crate::denoise::high_quality_delay_samples(44_100)
        );
        config.effects[0].enabled = false;
        assert_eq!(config.effect_latency_samples(48_000), 0);
        let mut gate = chain(EffectKind::Gate);
        gate.effects[0].high_quality = true;
        assert_eq!(gate.effect_latency_samples(48_000), 0);
    }

    #[test]
    fn high_quality_mode_is_saved_only_when_on() {
        let saved = r#"{"bypassed":false,"effects":[{"kind":"noiseSuppression","inline":true}]}"#;
        let config: ChainConfig = serde_json::from_str(saved).unwrap();
        assert!(!config.effects[0].high_quality, "RNNoise unless asked");
        let written = serde_json::to_value(&config).unwrap();
        assert!(
            written["effects"][0].get("highQuality").is_none(),
            "{written}"
        );

        let high: ChainConfig = serde_json::from_str(
            r#"{"bypassed":false,"effects":[{"kind":"noiseSuppression","highQuality":true}]}"#,
        )
        .unwrap();
        assert!(high.effects[0].high_quality);
        assert_eq!(
            serde_json::to_value(&high).unwrap()["effects"][0]["highQuality"],
            true
        );
    }

    /// The high quality path of the live chain's first noise suppressor.
    fn live_path(processor: &ChainProcessor) -> Option<*const crate::denoise::deep::HighQuality> {
        processor.active.0.denoisers[0]
            .state
            .high_quality_path()
            .map(std::ptr::from_ref)
    }

    #[test]
    fn edits_keep_the_running_high_quality_path() {
        let mut config = chain(EffectKind::NoiseSuppression);
        config.effects[0].high_quality = true;
        let mut processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        let first = live_path(&processor).expect("prepared for high quality");
        let mut block = stereo_noise(480);
        processor.process(&mut block);

        // An edit to the range keeps the path that runs, and its service.
        config.effects[0].range_db = -24.0;
        processor.replace(config.prepare(48_000).unwrap());
        processor.process(&mut block);
        assert_eq!(live_path(&processor), Some(first));
        assert!(processor.active.0.denoisers[0].state.is_high_quality());

        // Switched away, the path goes out with the outgoing chain.
        config.effects[0].high_quality = false;
        processor.replace(config.prepare(48_000).unwrap());
        processor.process(&mut block);
        assert_eq!(live_path(&processor), None);
        assert!(!processor.active.0.denoisers[0].state.is_high_quality());

        // Switched back, the new chain's own path takes over.
        config.effects[0].high_quality = true;
        processor.replace(config.prepare(48_000).unwrap());
        assert!(live_path(&processor).is_some());
        assert!(processor.active.0.denoisers[0].state.is_high_quality());
        processor.process(&mut block);
        assert!(block.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn chains_without_inline_mode_read_and_write_as_before() {
        let saved = r#"{"bypassed":false,"effects":[{"kind":"noiseSuppression","rangeDb":-24.0}]}"#;
        let config: ChainConfig = serde_json::from_str(saved).unwrap();
        assert!(!config.effects[0].inline, "zero delay unless asked");
        let written = serde_json::to_value(&config).unwrap();
        assert!(written["effects"][0].get("inline").is_none(), "{written}");

        let inline: ChainConfig = serde_json::from_str(
            r#"{"bypassed":false,"effects":[{"kind":"noiseSuppression","inline":true}]}"#,
        )
        .unwrap();
        assert!(inline.effects[0].inline);
        assert_eq!(
            serde_json::to_value(&inline).unwrap()["effects"][0]["inline"],
            true
        );
    }

    #[test]
    fn switching_inline_mode_keeps_noise_suppression_running() {
        let zero = chain(EffectKind::NoiseSuppression);
        let mut inline = zero.clone();
        inline.effects[0].inline = true;
        // One chain switches mode three times; the other stays as it was.
        let mut switched = ChainProcessor::new(zero.prepare(48_000).unwrap(), 48_000);
        let mut reference = ChainProcessor::new(zero.prepare(48_000).unwrap(), 48_000);
        let input = stereo_noise(48_000 * 3);
        let switches = [100, 130, 160];
        let (mut settled, mut switched_energy, mut reference_energy) = (0.0, 0.0, 0.0);
        for (index, block) in input.chunks(960).enumerate() {
            match index {
                100 | 160 => switched.replace(inline.prepare(48_000).unwrap()),
                130 => switched.replace(zero.prepare(48_000).unwrap()),
                _ => {}
            }
            let (mut a, mut b) = (block.to_vec(), block.to_vec());
            switched.process(&mut a);
            reference.process(&mut b);
            match index {
                50..100 => settled += rms(&b) / 50.0,
                100..250 => {
                    switched_energy += rms(&a).powi(2);
                    reference_energy += rms(&b).powi(2);
                }
                _ => {}
            }
            // Each switch crossfades: no burst of noise, no restart.
            if switches.iter().any(|&at| (at..at + 3).contains(&index)) {
                assert!(
                    rms(&a) < 2.0 * settled,
                    "block {index}: {:.1}x the settled floor",
                    rms(&a) / settled
                );
            }
        }
        assert!(
            switched_energy < 1.1 * reference_energy,
            "{:.1} dB over the chain that never switched",
            10.0 * (switched_energy / reference_energy).log10()
        );
    }

    #[test]
    fn gain_bypass_and_order_are_observable() {
        let mut c = chain(EffectKind::Gain);
        c.effects[0].gain_db = -6.0206;
        let mut data = [1.0, -0.5];
        run(&c, &mut data);
        assert!((data[0] - 0.5).abs() < 1e-5);
        c.effects[0].enabled = false;
        let mut data = [0.25, -0.5];
        run(&c, &mut data);
        assert_eq!(data, [0.25, -0.5]);
        c.effects[0].enabled = true;
        c.bypassed = true;
        run(&c, &mut data);
        assert_eq!(data, [0.25, -0.5]);
        c.bypassed = false;
        c.effects[0].gain_db = 12.0;
        c.effects.push(EffectConfig {
            kind: EffectKind::Limiter,
            ..Default::default()
        });
        let mut a = [1.0, 1.0];
        run(&c, &mut a);
        c.effects.swap(0, 1);
        let mut b = [1.0, 1.0];
        run(&c, &mut b);
        assert!(b[0] > a[0] * 2.0);
    }
    fn rms_at(config: &ChainConfig, hz: f32) -> f32 {
        let mut data: Vec<f32> = (0..48_000)
            .flat_map(|i| {
                let v = (i as f32 * std::f32::consts::TAU * hz / 48_000.0).sin() * 0.2;
                [v, v]
            })
            .collect();
        run(config, &mut data);
        (data[48_000..].iter().map(|v| v * v).sum::<f32>() / 48_000.0).sqrt()
    }
    #[test]
    fn high_pass_rejects_dc_and_low_frequencies() {
        let c = chain(EffectKind::HighPass);
        let mut dc = vec![0.5; 96_000];
        run(&c, &mut dc);
        assert!(dc[90_000..].iter().all(|v| v.abs() < 1e-6));
        assert!(rms_at(&c, 20.0) < rms_at(&c, 1000.0) * 0.1);
    }
    #[test]
    fn equalizer_has_the_requested_center_gain() {
        let mut c = chain(EffectKind::Equalizer);
        c.effects[0].frequency_hz = 1000.0;
        let flat = rms_at(&c, 1000.0);
        c.effects[0].gain_db = 6.0;
        let boosted = rms_at(&c, 1000.0);
        assert!((20.0 * (boosted / flat).log10() - 6.0).abs() < 0.05);
    }
    fn band(shape: EqShape, frequency_hz: f32, gain_db: f32, q: f32) -> EqBand {
        EqBand {
            shape,
            enabled: true,
            frequency_hz,
            gain_db,
            q,
            ..EqBand::default()
        }
    }
    #[test]
    fn equalizer_bands_shape_the_response_independently() {
        let flat = 0.2 / 2f32.sqrt(); // RMS of the unprocessed test tone

        let db = |c: &ChainConfig, hz: f32| 20.0 * (rms_at(c, hz) / flat).log10();
        let mut c = chain(EffectKind::Equalizer);
        c.effects[0].bands = Some(vec![
            band(EqShape::Bell, 1000.0, 9.0, 4.0),
            band(EqShape::Bell, 4000.0, -6.0, 4.0),
            band(EqShape::LowShelf, 60.0, 6.0, 0.707),
            band(EqShape::HighCut, 15_000.0, 0.0, 0.707),
        ]);
        assert!((db(&c, 1000.0) - 9.0).abs() < 0.2, "{}", db(&c, 1000.0));
        assert!((db(&c, 4000.0) + 6.0).abs() < 0.2, "{}", db(&c, 4000.0));
        assert!((db(&c, 25.0) - 6.0).abs() < 0.5, "{}", db(&c, 25.0));
        assert!(db(&c, 300.0).abs() < 0.5, "{}", db(&c, 300.0));
        // A disabled band is flat and keeps the others where they were.
        c.effects[0].bands.as_mut().unwrap()[0].enabled = false;
        assert!(db(&c, 1000.0).abs() < 0.3, "{}", db(&c, 1000.0));
        assert!((db(&c, 4000.0) + 6.0).abs() < 0.2);

        let mut cuts = chain(EffectKind::Equalizer);
        cuts.effects[0].bands = Some(vec![
            band(EqShape::LowCut, 200.0, 0.0, 0.707),
            band(EqShape::HighShelf, 8000.0, -12.0, 0.707),
            band(EqShape::Notch, 2000.0, 0.0, 8.0),
        ]);
        assert!(db(&cuts, 50.0) < -20.0);
        assert!(
            (db(&cuts, 18_000.0) + 12.0).abs() < 1.0,
            "{}",
            db(&cuts, 18_000.0)
        );
        assert!(db(&cuts, 2000.0) < -30.0);
        assert!(db(&cuts, 700.0).abs() < 0.5, "{}", db(&cuts, 700.0));
    }
    #[test]
    fn an_equalizer_has_a_level_and_a_name_of_its_own() {
        let mut c = chain(EffectKind::Equalizer);
        c.effects[0].bands = Some(vec![band(EqShape::Bell, 1000.0, 6.0, 1.0); 1]);
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("outputDb") && !json.contains("label"));
        c.effects[0].output_db = -6.0;
        c.effects[0].label = Some("HD 650".into());
        let read: ChainConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(read, c);
        let mut processor = ChainProcessor::new(c.prepare(48_000).unwrap(), 48_000);
        let input: Vec<f32> = (0..48_000)
            .flat_map(|i| [(i as f32 * std::f32::consts::TAU * 1000.0 / 48_000.0).sin() * 0.2; 2])
            .collect();
        let mut data = input.clone();
        for block in data.chunks_mut(256) {
            processor.process(block);
        }
        let peak = |d: &[f32]| d[48_000..].iter().fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(
            (peak(&data) / peak(&input) - 1.0).abs() < 0.01,
            "{}",
            peak(&data)
        );
        c.effects[0].output_db = 31.0;
        assert!(c.validate().is_err());
    }
    #[test]
    fn equalizer_band_limits_are_validated() {
        let mut c = chain(EffectKind::Equalizer);
        c.effects[0].bands = Some(vec![EqBand::default(); MAX_EQ_BANDS]);
        assert!(c.validate().is_ok());
        c.effects[0].bands.as_mut().unwrap().push(EqBand::default());
        assert!(c.validate().is_err());
        c.effects[0].bands = Some(vec![band(EqShape::Bell, 10.0, 0.0, 1.0)]);
        assert!(c.validate().is_err());
        c.effects[0].bands = Some(vec![band(EqShape::Bell, 1000.0, f32::NAN, 1.0)]);
        assert!(c.validate().is_err());
        let json = r#"{"kind":"equalizer","bands":[{"shape":"lowShelf","frequencyHz":120,"gainDb":3,"q":0.7}]}"#;
        let parsed: EffectConfig = serde_json::from_str(json).unwrap();
        let bands = parsed.bands.unwrap();
        assert_eq!(bands[0].shape, EqShape::LowShelf);
        assert!(bands[0].enabled);
        // No bands at all is a flat EQ, not the legacy single bell.
        let mut flat = chain(EffectKind::Equalizer);
        flat.effects[0].gain_db = 12.0;
        flat.effects[0].frequency_hz = 1000.0;
        flat.effects[0].bands = Some(Vec::new());
        let mut data = vec![0.0; 9_600];
        for (i, f) in data.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *f = [(i as f32 * 0.13).sin() * 0.3; 2];
        }
        let input = data.clone();
        run(&flat, &mut data);
        assert_eq!(data, input);
        // Older presets without bands still serialize without the field.
        let legacy = serde_json::to_string(&EffectConfig::default()).unwrap();
        assert!(!legacy.contains("bands"));
    }
    #[test]
    fn dragging_an_eq_band_keeps_the_level_steady() {
        // A curve drag sends a burst of rebuilt chains. With a band restarted
        // from silence each time, a resonant low band never settles and the
        // level sags; continuing its history keeps it at the steady value.
        let mut c = chain(EffectKind::Equalizer);
        c.effects[0].bands = Some(vec![
            band(EqShape::Bell, 100.0, 6.0, 4.0),
            band(EqShape::Bell, 3000.0, 0.0, 1.0),
        ]);
        let mut processor = ChainProcessor::new(c.prepare(48_000).unwrap(), 48_000);
        let tone = |start: usize, frames: usize| -> Vec<f32> {
            (start..start + frames)
                .flat_map(|i| {
                    let v = (i as f32 * std::f32::consts::TAU * 100.0 / 48_000.0).sin() * 0.2;
                    [v, v]
                })
                .collect()
        };
        let mut warm = tone(0, 48_000);
        processor.process(&mut warm);
        let steady = warm[48_000..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let mut position = 48_000;
        let mut lowest = f32::MAX;
        for step in 0..40 {
            // Move only the second band, as a drag of that node would.
            let moved = &mut c.effects[0].bands.as_mut().unwrap()[1];
            moved.frequency_hz = 3000.0 + step as f32 * 50.0;
            moved.gain_db = (step % 7) as f32;
            processor.replace(c.prepare(48_000).unwrap());
            let mut block = tone(position, 480);
            processor.process(&mut block);
            position += 480;
            // Peak over one 100 Hz cycle.
            lowest = lowest.min(block.iter().fold(0.0f32, |m, v| m.max(v.abs())));
        }
        assert!(
            lowest > steady * 0.97,
            "level sagged to {lowest} from {steady}"
        );
    }
    #[test]
    fn dynamics_are_stereo_linked_and_limiter_bounds_samples() {
        let mut limiter = chain(EffectKind::Limiter);
        limiter.effects[0].ceiling_db = -3.0;
        let mut samples = vec![0.0; 96_000];
        for f in samples.as_chunks_mut::<2>().0 {
            *f = [4.0, 1.0];
        }
        run(&limiter, &mut samples);
        let ceiling = db_to_gain(-3.0);
        assert!(samples.iter().all(|v| v.abs() <= ceiling + 1e-6));
        assert!((samples[0] / samples[1] - 4.0).abs() < 1e-5);
        let mut compressor = chain(EffectKind::Compressor);
        compressor.effects[0].threshold_db = -20.0;
        compressor.effects[0].ratio = 4.0;
        let mut data = vec![1.0; 96_000];
        run(&compressor, &mut data);
        assert!((20.0 * data[95_999].log10() + 15.0).abs() < 0.1);
        let gate = chain(EffectKind::Gate);
        let mut quiet = vec![1e-4; 96_000];
        run(&gate, &mut quiet);
        assert!(quiet.iter().all(|v| v.abs() < 1e-8));
        let mut loud = vec![0.5; 96_000];
        run(&gate, &mut loud);
        assert!((loud[95_999] - 0.5).abs() < 1e-5);
    }
    #[test]
    fn updates_fade_and_remain_finite_at_supported_rates() {
        for rate in [8000, 44_100, 48_000, 192_000, 768_000] {
            let c = chain(EffectKind::Gain);
            let mut p = ChainProcessor::new(c.prepare(rate).unwrap(), rate);
            let mut muted = c.clone();
            muted.effects[0].gain_db = -60.0;
            p.replace(muted.prepare(rate).unwrap());
            let mut data = vec![1.0; (rate / 100) as usize * 2];
            p.process(&mut data);
            assert!(data[0] > 0.9);
            assert!((data[data.len() - 1] - 0.001).abs() < 1e-5);
            assert!(data.iter().all(|v| v.is_finite()));
            assert!(p.can_update());
        }
    }
    /// Test node: multiplies by a factor and counts how many frames it saw.
    struct Scale {
        factor: f32,
        frames: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl PluginNode for Scale {
        fn process(&mut self, stereo: &mut [f32]) {
            assert!(stereo.len() <= MAX_BLOCK_FRAMES * 2, "blocks are bounded");
            self.frames
                .fetch_add(stereo.len() / 2, std::sync::atomic::Ordering::Relaxed);
            for sample in stereo {
                *sample *= self.factor;
            }
        }
    }
    fn plugin(id: &str) -> EffectConfig {
        EffectConfig {
            kind: EffectKind::Plugin,
            plugin: Some(PluginRef {
                id: id.into(),
                path: "C:/x.vst3".into(),
                class_id: "0123456789ABCDEF0123456789ABCDEF".into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }
    fn scale(
        factor: f32,
    ) -> (
        Box<dyn PluginNode>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let frames = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        (
            Box::new(Scale {
                factor,
                frames: frames.clone(),
            }),
            frames,
        )
    }
    fn with_node(
        chain: &ChainConfig,
        node: Box<dyn PluginNode>,
    ) -> (ChainProcessor, rtrb::Consumer<Retired>) {
        let prepared = chain.prepare_with(48_000, |_| Some(3)).unwrap();
        let (retired, mut returned) = rtrb::RingBuffer::new(8);
        let mut processor = ChainProcessor::new(prepared.clone(), 48_000).with_retired(retired);
        let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
        slots[3] = SlotChange::Set(node);
        processor.apply(ChainUpdate {
            chain: prepared,
            slots,
        });
        while returned.pop().is_ok() {}
        (processor, returned)
    }

    #[test]
    fn plugin_stages_run_in_chain_order_in_bounded_blocks() {
        let mut c = chain(EffectKind::Gain);
        c.effects[0].gain_db = 20.0;
        c.effects.push(plugin("p1"));
        c.effects.push(EffectConfig {
            kind: EffectKind::Limiter,
            ceiling_db: -6.0206,
            ..Default::default()
        });
        let (node, frames) = scale(0.0);
        let (mut processor, _) = with_node(&c, node);
        let mut data = vec![0.1; 3000 * 2];
        processor.process(&mut data);
        // Gain then a muting plugin then the limiter: silence, every frame seen once.
        assert!(data.iter().all(|v| *v == 0.0));
        assert_eq!(frames.load(std::sync::atomic::Ordering::Relaxed), 3000);
    }

    #[test]
    fn a_plugin_without_a_node_or_slot_passes_audio_through() {
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("p1"));
        let mut data = [0.25, -0.5];
        run(&c, &mut data);
        assert_eq!(data, [0.25, -0.5]);
    }

    #[test]
    fn built_in_edits_fade_while_the_plugin_runs_once_per_frame() {
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("p1"));
        let (node, frames) = scale(0.5);
        let (mut processor, _) = with_node(&c, node);
        let mut warm = vec![1.0; 480 * 2];
        processor.process(&mut warm);
        c.effects[0].gain_db = -6.0206;
        processor.replace(c.prepare_with(48_000, |_| Some(3)).unwrap());
        let mut data = vec![1.0; 480 * 2];
        processor.process(&mut data);
        assert_eq!(frames.load(std::sync::atomic::Ordering::Relaxed), 960);
        assert!(data[0] > 0.49, "fade starts from the old gain");
        assert!(
            (data[data.len() - 1] - 0.25).abs() < 1e-4,
            "and lands on the new gain"
        );
    }

    #[test]
    fn editing_gain_preserves_the_history_of_unchanged_effects() {
        for kind in [
            EffectKind::HighPass,
            EffectKind::Equalizer,
            EffectKind::Gate,
            EffectKind::Compressor,
            EffectKind::Limiter,
        ] {
            let mut c = chain(kind);
            c.effects[0].attack_ms = 200.0;
            c.effects[0].release_ms = 1000.0;
            c.effects[0].frequency_hz = 80.0;
            c.effects[0].q = 20.0;
            c.effects[0].gain_db = 12.0;
            c.effects[0].ceiling_db = -12.0;
            c.effects.push(EffectConfig::default());
            let prepared = c.prepare(48_000).unwrap();
            let mut edited = ChainProcessor::new(prepared.clone(), 48_000);
            let mut reference = ChainProcessor::new(prepared, 48_000);
            let mut warm = vec![0.5; 96_000 * 2];
            edited.process(&mut warm);
            warm.fill(0.5);
            reference.process(&mut warm);

            // Same path as a live gain-slider edit: all stages are prepared
            // again, but only the final gain's settings actually changed.
            c.effects[1].gain_db = -6.0206;
            edited.replace(c.prepare(48_000).unwrap());
            let mut actual = [0.5; 960 * 2];
            let mut expected = actual;
            edited.process(&mut actual);
            reference.process(&mut expected);
            let gain = db_to_gain(c.effects[1].gain_db);
            let error = actual[480..]
                .iter()
                .zip(&expected[480..])
                .map(|(a, b)| (a - b * gain).abs())
                .fold(0.0f32, f32::max);
            assert!(error < 1e-5, "{kind:?} lost its history: error {error}");
        }
    }

    #[test]
    fn replaced_and_cleared_nodes_are_returned_not_dropped() {
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("p1"));
        let (node, _) = scale(1.0);
        let (mut processor, mut returned) = with_node(&c, node);
        let (other, other_frames) = scale(2.0);
        let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
        slots[3] = SlotChange::Set(other);
        processor.apply(ChainUpdate {
            chain: c.prepare_with(48_000, |_| Some(3)).unwrap(),
            slots,
        });
        assert!(matches!(returned.pop(), Ok(Retired::Node(_))));
        assert!(matches!(returned.pop(), Ok(Retired::Other(_))));
        let mut data = vec![0.25; 960 * 2];
        processor.process(&mut data);
        assert_eq!(other_frames.load(std::sync::atomic::Ordering::Relaxed), 960);
        assert!((data[data.len() - 1] - 0.5).abs() < 1e-6);

        c.effects.pop();
        let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
        slots[3] = SlotChange::Clear;
        processor.apply(ChainUpdate {
            chain: c.prepare(48_000).unwrap(),
            slots,
        });
        assert!(matches!(returned.pop(), Ok(Retired::Node(_))));
        assert!(matches!(returned.pop(), Ok(Retired::Other(_))));
        let mut data = vec![0.25; 960 * 2];
        processor.process(&mut data);
        assert!((data[data.len() - 1] - 0.25).abs() < 1e-6);
        assert_eq!(processor.leaked(), 0);
    }

    /// Test node: delays by `latency` frames (and reports it), inverting.
    struct DelayInvert {
        latency: usize,
        line: std::collections::VecDeque<f32>,
    }
    impl DelayInvert {
        fn boxed(latency: usize) -> Box<dyn PluginNode> {
            Box::new(Self {
                latency,
                line: std::iter::repeat_n(0.0, latency * 2).collect(),
            })
        }
    }
    impl PluginNode for DelayInvert {
        fn process(&mut self, stereo: &mut [f32]) {
            for sample in stereo {
                self.line.push_back(*sample);
                *sample = -self.line.pop_front().unwrap();
            }
        }
        fn latency(&self) -> u32 {
            self.latency as u32
        }
    }

    /// Gain ×2, a plugin, gain ×2 again.
    fn gain_plugin_gain() -> ChainConfig {
        let mut c = chain(EffectKind::Gain);
        c.effects[0].gain_db = 6.0206;
        c.effects.push(plugin("p1"));
        c.effects.push(EffectConfig {
            kind: EffectKind::Gain,
            gain_db: 6.0206,
            ..Default::default()
        });
        c
    }

    fn sine(frames: std::ops::Range<usize>) -> Vec<f32> {
        frames
            .flat_map(|i| {
                let v = (i as f32 * 0.01).sin() * 0.1;
                [v, -v]
            })
            .collect()
    }

    #[test]
    fn the_monitor_taps_before_the_first_plugin_that_adds_delay() {
        let (mut processor, _) = with_node(&gain_plugin_gain(), DelayInvert::boxed(100));
        assert_eq!(processor.first_slow_stage(), Some(1));
        // More than one block, so each block's copy lands in its place. The
        // first block runs while the update fades in, the rest after it.
        for range in [0..3_000, 3_000..6_000] {
            let input = sine(range);
            let mut data = input.clone();
            let mut early = vec![9.0f32; input.len() + 6];
            assert!(processor.process_with_monitor(
                &mut data,
                Some(MonitorTap::SkipSlow),
                &mut early
            ));
            for (index, (heard, sent)) in early.iter().zip(&input).enumerate() {
                assert!((heard - sent * 2.0).abs() < 1e-5, "{index}: {heard} {sent}");
            }
            assert_eq!(early[input.len()..], [9.0; 6], "nothing past the block");
            // The stream still gets the whole chain: doubled, inverted with
            // the plugin's delay, doubled again.
            for frame in 200..3_000 {
                let want = -input[(frame - 100) * 2] * 4.0;
                assert!((data[frame * 2] - want).abs() < 1e-4, "{frame}");
            }
        }
    }

    /// A plugin, Tune with two versions, gain ×2, and a plugin again.
    fn two_versions() -> ChainConfig {
        let mut c = tuned(100.0);
        c.effects[0].tune.as_mut().unwrap().two_versions = true;
        c.effects.insert(0, plugin("p1"));
        c.effects.push(EffectConfig {
            kind: EffectKind::Gain,
            gain_db: 6.0206,
            ..Default::default()
        });
        c.effects.push(plugin("p2"));
        c
    }

    /// `two_versions` with both plugins loaded, past its first fade.
    fn two_versions_running(first: usize) -> ChainProcessor {
        let slot = |plugin: &PluginRef| Some(usize::from(plugin.id == "p2"));
        let prepared = two_versions().prepare_with(48_000, slot).unwrap();
        let mut update = ChainUpdate::from(prepared.clone());
        update.slots[0] = SlotChange::Set(DelayInvert::boxed(first));
        update.slots[1] = SlotChange::Set(DelayInvert::boxed(0));
        let mut processor = ChainProcessor::new(prepared, 48_000).with_scope(eq_scope::MIC);
        processor.apply(update);
        let mut warm = [0.0; 1_024];
        processor.process_with_monitor(&mut warm, Some(MonitorTap::FullChain), &mut [0.0; 1_024]);
        assert!(processor.can_update());
        processor
    }

    #[test]
    fn the_user_hears_the_quick_version_and_others_the_careful_one() {
        // The stand-in turns the voice around, twice as loud when careful.
        let mut processor = two_versions_running(0);
        let (mut data, mut early) = ([0.1f32; 256], [9.0f32; 256]);
        let full = Some(MonitorTap::FullChain);
        assert!(processor.process_with_monitor(&mut data, full, &mut early));
        // Both had the first plugin, once; only others get the second one.
        assert!(data.iter().all(|v| (v + 0.4).abs() < 1e-5), "{}", data[0]);
        assert!(early.iter().all(|v| (v - 0.2).abs() < 1e-5), "{}", early[0]);

        // What comes before Tune and is slow is left out of the headphones.
        let mut processor = two_versions_running(100);
        let (mut data, mut early) = ([0.1f32; 256], [9.0f32; 256]);
        let skip = Some(MonitorTap::SkipSlow);
        assert!(processor.process_with_monitor(&mut data, skip, &mut early));
        assert!(early.iter().all(|v| (v + 0.2).abs() < 1e-5), "{}", early[0]);

        let mut data = [0.1f32; 256];
        assert!(processor.process_with_monitor(&mut data, Some(MonitorTap::MicOnly), &mut early));
        assert_eq!(early, [0.1; 256]);
    }

    #[test]
    fn the_quick_version_runs_only_for_a_monitor() {
        let mut processor = two_versions_running(0);
        let blocks =
            |p: &ChainProcessor| p.heard.as_ref().unwrap().active.0.tuners[0].reading().note;
        let before = blocks(&processor);
        assert!(!processor.process_with_monitor(&mut [0.1; 256], None, &mut []));
        assert_eq!(blocks(&processor), before);
        assert_eq!(two_versions().effect_latency_samples(48_000), 960);
    }

    #[test]
    fn two_versions_can_be_switched_on_and_off_and_edited() {
        let (retired, mut back) = rtrb::RingBuffer::new(16);
        let mut one = two_versions();
        one.effects[1].tune.as_mut().unwrap().two_versions = false;
        let mut processor = ChainProcessor::new(one.prepare(48_000).unwrap(), 48_000)
            .with_scope(eq_scope::MIC)
            .with_retired(retired);
        let full = Some(MonitorTap::FullChain);
        let run = |processor: &mut ChainProcessor| {
            let (mut data, mut early) = ([0.1f32; 1_024], [9.0f32; 1_024]);
            let own = processor.process_with_monitor(&mut data, full, &mut early);
            (own, data[1_023], early[1_023])
        };
        assert!(!run(&mut processor).0);
        processor.replace(two_versions().prepare(48_000).unwrap());
        let (own, sent, heard) = run(&mut processor);
        assert!(own && (sent + 0.4).abs() < 1e-5 && (heard + 0.2).abs() < 1e-5);
        // Its knobs reach both, and neither starts again.
        let mut edit = two_versions();
        edit.effects[1].mix = 50.0;
        processor.replace(edit.prepare(48_000).unwrap());
        let (own, sent, heard) = run(&mut processor);
        assert!(own && (sent + 0.2).abs() < 1e-5 && (heard + 0.1).abs() < 1e-5);
        let branch = processor.heard.as_ref().unwrap();
        assert_eq!(branch.active.0.tuners[0].reading().note, 2);
        assert_eq!(processor.active.0.tuners[0].reading().note, 2);
        processor.replace(one.prepare(48_000).unwrap());
        assert!(!run(&mut processor).0);
        assert_eq!(std::iter::from_fn(|| back.pop().ok()).count(), 5);
        assert_eq!(processor.leaked(), 0);

        // A chain nobody monitors hands the spare one back untouched.
        let (retired, mut back) = rtrb::RingBuffer::new(4);
        let mut channel =
            ChainProcessor::new(one.prepare(48_000).unwrap(), 48_000).with_retired(retired);
        channel.replace(two_versions().prepare(48_000).unwrap());
        assert!(!run(&mut channel).0);
        assert_eq!(std::iter::from_fn(|| back.pop().ok()).count(), 2);
    }

    #[test]
    fn mic_only_hears_the_input_and_the_full_chain_hears_the_output() {
        let (mut processor, _) = with_node(&gain_plugin_gain(), DelayInvert::boxed(100));
        let input = sine(0..2_000);
        let mut data = input.clone();
        let mut early = vec![0.0f32; input.len()];
        assert!(processor.process_with_monitor(&mut data, Some(MonitorTap::MicOnly), &mut early));
        assert_eq!(early, input);
        assert_ne!(data, input);

        // The whole chain is the processed block itself: `early` is left alone.
        let mut data = sine(2_000..4_000);
        let mut early = vec![9.0f32; data.len()];
        assert!(!processor.process_with_monitor(
            &mut data,
            Some(MonitorTap::FullChain),
            &mut early
        ));
        assert!(early.iter().all(|&v| v == 9.0));
    }

    #[test]
    fn skipping_slow_effects_skips_inline_noise_suppression() {
        let mut config = ChainConfig {
            bypassed: false,
            effects: vec![
                EffectConfig {
                    kind: EffectKind::Gain,
                    gain_db: 6.0206,
                    ..Default::default()
                },
                EffectConfig {
                    kind: EffectKind::NoiseSuppression,
                    ..Default::default()
                },
            ],
        };
        let processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        assert_eq!(processor.first_slow_stage(), None, "no delay by default");

        config.effects[1].inline = true;
        let mut processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        assert_eq!(processor.first_slow_stage(), Some(1));
        let input = sine(0..2_000);
        let mut data = input.clone();
        let mut early = vec![9.0f32; input.len()];
        assert!(processor.process_with_monitor(&mut data, Some(MonitorTap::SkipSlow), &mut early));
        // The monitor hears the gain before noise suppression, undelayed.
        for (index, (heard, sent)) in early.iter().zip(&input).enumerate() {
            assert!((heard - sent * 2.0).abs() < 1e-4, "{index}: {heard} {sent}");
        }

        // Turned off, it is not in the way.
        config.effects[1].enabled = false;
        let processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        assert_eq!(processor.first_slow_stage(), None);

        // High quality mode holds the voice back too.
        config.effects[1].enabled = true;
        config.effects[1].inline = false;
        config.effects[1].high_quality = true;
        let processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        assert_eq!(processor.first_slow_stage(), Some(1));
    }

    #[test]
    fn skipping_slow_effects_hears_the_whole_chain_when_none_adds_delay() {
        let (mut processor, _) = with_node(&gain_plugin_gain(), DelayInvert::boxed(0));
        assert_eq!(processor.first_slow_stage(), None);
        let mut data = sine(0..512);
        let mut early = vec![9.0f32; data.len()];
        assert!(!processor.process_with_monitor(&mut data, Some(MonitorTap::SkipSlow), &mut early));
        assert!(early.iter().all(|&v| v == 9.0));

        // A plugin turned off is not in the way either.
        let mut c = gain_plugin_gain();
        c.effects[1].enabled = false;
        let (processor, _) = with_node(&c, DelayInvert::boxed(100));
        assert_eq!(processor.first_slow_stage(), None);
    }

    #[test]
    fn the_monitor_tap_round_trips_through_its_bits_and_its_name() {
        for tap in [
            MonitorTap::FullChain,
            MonitorTap::SkipSlow,
            MonitorTap::MicOnly,
        ] {
            assert_eq!(MonitorTap::from_bits(tap.to_bits()), tap);
        }
        assert_eq!(MonitorTap::from_bits(99), MonitorTap::FullChain);
        assert_eq!(MonitorTap::default(), MonitorTap::FullChain);
        assert_eq!(
            serde_json::to_string(&MonitorTap::SkipSlow).unwrap(),
            r#""skipSlow""#
        );
        assert_eq!(
            serde_json::from_str::<MonitorTap>(r#""micOnly""#).unwrap(),
            MonitorTap::MicOnly
        );
    }

    #[test]
    fn a_built_in_below_full_amount_blends_its_input_back() {
        let mut c = chain(EffectKind::Gain);
        c.effects[0].gain_db = 6.0206;
        c.effects[0].mix = 50.0;
        let mut data = vec![0.25; 64];
        run(&c, &mut data);
        // Half of the doubled signal plus half of the untouched one.
        assert!(data.iter().all(|v| (v - 0.375).abs() < 1e-4), "{}", data[0]);
        // The compressor still applies its own mix exactly once.
        let mut compressor = chain(EffectKind::Compressor);
        compressor.effects[0].mix = 0.0;
        let mut data = vec![0.5; 64];
        run(&compressor, &mut data);
        assert!(data.iter().all(|v| (v - 0.5).abs() < 1e-6));
        // A disabled effect ignores its amount.
        c.effects[0].enabled = false;
        let mut data = vec![0.25; 64];
        run(&c, &mut data);
        assert!(data.iter().all(|v| *v == 0.25));
    }

    #[test]
    fn a_plugin_below_full_amount_blends_its_input_delayed_by_its_latency() {
        // An inverting plugin with 300 frames of latency, half wet: with the
        // dry share lined up, the two cancel exactly; unaligned, they wouldn't.
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("p1"));
        c.effects[1].mix = 50.0;
        let (mut processor, _) = with_node(&c, DelayInvert::boxed(300));
        let mut warm: Vec<f32> = (0..4_800)
            .flat_map(|i| {
                let v = (i as f32 * 0.05).sin() * 0.5;
                [v, -v]
            })
            .collect();
        processor.process(&mut warm);
        let mut data: Vec<f32> = (4_800..9_600)
            .flat_map(|i| {
                let v = (i as f32 * 0.05).sin() * 0.5;
                [v, -v]
            })
            .collect();
        processor.process(&mut data);
        let peak = data.iter().fold(0.0f32, |peak, v| peak.max(v.abs()));
        assert!(peak < 1e-5, "{peak}");
    }

    #[test]
    fn a_plugin_stays_fully_wet_until_it_has_enough_history() {
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("p1"));
        c.effects[1].mix = 0.0;
        let (mut processor, _) = with_node(&c, DelayInvert::boxed(100));
        // The first block has no input 100 frames back: blending in silence
        // would drop the level, so it is all plugin (silent while the plugin's
        // delay fills, then the inverted input).
        let mut data = vec![0.5; 128 * 2];
        processor.process(&mut data);
        assert!(data[..200].iter().all(|v| *v == 0.0));
        assert!(data[200..].iter().all(|v| *v == -0.5));
        let mut data = vec![0.5; 400 * 2];
        processor.process(&mut data);
        // Then it ramps over a block to the untouched input.
        assert!(
            (data[data.len() - 1] - 0.5).abs() < 1e-6,
            "{}",
            data[data.len() - 1]
        );
        let mut data = vec![0.5; 64 * 2];
        processor.process(&mut data);
        assert!(data.iter().all(|v| (v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn changing_a_plugins_amount_ramps_and_keeps_its_history() {
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("p1"));
        let (node, _) = scale(0.0);
        let (mut processor, _) = with_node(&c, node);
        let mut warm = vec![1.0; 480 * 2];
        processor.process(&mut warm);
        assert!(warm.iter().all(|v| *v == 0.0));
        c.effects[1].mix = 0.0;
        processor.replace(c.prepare_with(48_000, |_| Some(3)).unwrap());
        let mut data = vec![1.0; 480 * 2];
        processor.process(&mut data);
        // From silence to the untouched input in steps, not at once.
        assert!(data[0] < 0.01, "{}", data[0]);
        assert!(data.windows(4).all(|w| (w[2] - w[0]).abs() < 0.01));
        assert!((data[data.len() - 1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn non_finite_plugin_output_is_silenced() {
        struct Broken;
        impl PluginNode for Broken {
            fn process(&mut self, stereo: &mut [f32]) {
                stereo.fill(f32::NAN);
            }
        }
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("p1"));
        let (mut processor, _) = with_node(&c, Box::new(Broken));
        let mut data = vec![0.5; 64];
        processor.process(&mut data);
        assert!(data.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn plugin_references_are_validated() {
        let mut c = chain(EffectKind::Gain);
        c.effects.push(plugin("same"));
        c.effects.push(plugin("same"));
        assert!(c.validate().is_err(), "an instance appears once");
        c.effects.pop();
        c.effects[1].plugin.as_mut().unwrap().class_id = "nothex".into();
        assert!(c.validate().is_err());
        c.effects[1].plugin = None;
        assert!(c.validate().is_err());
        let json = r#"{"bypassed":false,"effects":[{"kind":"plugin","plugin":{"path":"C:/a.vst3","classId":"0123456789ABCDEF0123456789ABCDEF","name":"A"}}]}"#;
        let parsed: ChainConfig = serde_json::from_str(json).unwrap();
        assert!(parsed.validate().is_ok(), "clients may leave the ID empty");
        assert!(
            !serde_json::to_string(&parsed)
                .unwrap()
                .contains("controllerState")
        );
    }

    #[test]
    fn invalid_configs_never_reach_audio() {
        let mut c = chain(EffectKind::Gain);
        c.effects[0].gain_db = f32::NAN;
        assert!(c.validate().is_err());
        c.effects[0].gain_db = 99.0;
        assert!(c.validate().is_err());
        c.effects = vec![EffectConfig::default(); MAX_EFFECTS + 1];
        assert!(c.validate().is_err());
    }

    /// Response at `hz` in dB. The tone's phase is kept in f64: an f32 phase
    /// adds noise around -85 dB, which would hide steep slopes.
    fn eq_db(bands: Vec<EqBand>, hz: f32) -> f32 {
        let mut c = chain(EffectKind::Equalizer);
        c.effects[0].bands = Some(bands);
        let mut data: Vec<f32> = (0..48_000)
            .flat_map(|i| {
                let v = (i as f64 * std::f64::consts::TAU * f64::from(hz) / 48_000.0).sin() * 0.2;
                [v as f32; 2]
            })
            .collect();
        run(&c, &mut data);
        let rms = (data[48_000..].iter().map(|v| v * v).sum::<f32>() / 48_000.0).sqrt();
        20.0 * (rms / (0.2 / 2f32.sqrt())).log10()
    }
    #[test]
    fn cut_slopes_fall_by_their_steepness_per_octave() {
        for slope in CUT_SLOPES {
            let cut = EqBand {
                slope_db: slope,
                ..band(EqShape::LowCut, 4000.0, 0.0, 0.707)
            };
            // Below a Butterworth corner the response falls by about the
            // nominal slope. The steepest ones are measured near it, before
            // they reach the noise of the samples.
            let (from, to) = if slope > 48.0 {
                (2800.0, 2000.0)
            } else {
                (2000.0, 1000.0)
            };
            let fall = eq_db(vec![cut], from) - eq_db(vec![cut], to);
            let want = slope * (from / to).log2();
            assert!((fall - want).abs() < 0.08 * want + 0.5, "{slope}: {fall}");
            // Every slope is 3 dB down at the corner and flat well above it.
            assert!((eq_db(vec![cut], 4000.0) + 3.0).abs() < 0.3, "{slope}");
            assert!(eq_db(vec![cut], 16_000.0).abs() < 0.35, "{slope}");
        }
        let high = EqBand {
            slope_db: 48.0,
            ..band(EqShape::HighCut, 1000.0, 0.0, 0.707)
        };
        assert!(eq_db(vec![high], 4000.0) < -90.0);
        let mut c = chain(EffectKind::HighPass);
        c.effects[0].slope_db = 24.0;
        let mut twelve = c.clone();
        twelve.effects[0].slope_db = 12.0;
        assert!(rms_at(&c, 40.0) < rms_at(&twelve, 40.0) * 0.5);
        c.effects[0].slope_db = 10.0;
        assert!(c.validate().is_err());
    }
    #[test]
    fn band_pass_and_tilt_shapes() {
        let pass = band(EqShape::BandPass, 1000.0, 0.0, 2.0);
        assert!(eq_db(vec![pass], 1000.0).abs() < 0.2);
        assert!(eq_db(vec![pass], 100.0) < -20.0);
        assert!(eq_db(vec![pass], 10_000.0) < -20.0);
        let tilt = band(EqShape::TiltShelf, 1000.0, 6.0, 0.707);
        assert!((eq_db(vec![tilt], 15_000.0) - 3.0).abs() < 0.4);
        assert!((eq_db(vec![tilt], 40.0) + 3.0).abs() < 0.4);
        assert!(eq_db(vec![tilt], 1000.0).abs() < 0.3);
    }
    /// The app draws `yap_eq_design`'s response. This measures the real thing:
    /// what the whole chain does to one click, on the part it works on and on
    /// the part it must leave alone.
    #[test]
    fn every_eq_band_does_what_the_app_draws() {
        use yap_eq_design::Tone;
        const RATE: u32 = 48_000;
        let shapes = [
            (EqShape::Bell, 9.0, 12.0),
            (EqShape::LowShelf, -7.0, 12.0),
            (EqShape::HighShelf, 5.0, 12.0),
            (EqShape::TiltShelf, 6.0, 12.0),
            (EqShape::Notch, 0.0, 12.0),
            (EqShape::BandPass, 0.0, 12.0),
            (EqShape::LowCut, 0.0, 6.0),
            (EqShape::LowCut, 0.0, 96.0),
            (EqShape::HighCut, 0.0, 18.0),
        ];
        let places = [
            Placement::Stereo,
            Placement::Left,
            Placement::Right,
            Placement::Mid,
            Placement::Side,
        ];
        for ((shape, gain_db, slope_db), placement) in
            shapes.into_iter().flat_map(|s| places.map(|p| (s, p)))
        {
            let band = EqBand {
                slope_db,
                placement,
                ..band(shape, 800.0, gain_db, 0.9)
            };
            let config = ChainConfig {
                bypassed: false,
                effects: vec![EffectConfig {
                    kind: EffectKind::Equalizer,
                    bands: Some(vec![band]),
                    ..EffectConfig::default()
                }],
            };
            let mut chain = ChainProcessor::new(config.prepare(RATE).unwrap(), RATE);
            let mut sound = vec![0.0f32; 2 * 16_384];
            sound[0] = 0.5;
            for block in sound.chunks_mut(960) {
                chain.process(block);
            }
            // The two parts of the sound: left and right, or mid and side.
            let mid_side = matches!(placement, Placement::Mid | Placement::Side);
            let part = |frame: &[f32], first: bool| {
                let (l, r) = (f64::from(frame[0]) * 2.0, f64::from(frame[1]) * 2.0);
                match (mid_side, first) {
                    (true, true) => l + r,
                    (true, false) => l - r,
                    (false, true) => l,
                    (false, false) => r,
                }
            };
            let db = |first: bool, hz: f64| {
                let (mut re, mut im) = (0.0, 0.0);
                for (n, frame) in sound.as_chunks::<2>().0.iter().enumerate() {
                    let (sin, cos) = (2.0 * PI * hz * n as f64 / f64::from(RATE)).sin_cos();
                    re += part(frame, first) * cos;
                    im -= part(frame, first) * sin;
                }
                10.0 * (re * re + im * im).max(1e-12).log10()
            };
            let drawn = sections(shape, 800.0, gain_db, 0.9, slope_db, f64::from(RATE));
            for hz in [90.0, 400.0, 800.0, 1300.0, 5000.0, 15_000.0] {
                let drawn = drawn.response(Tone::new(hz, f64::from(RATE))).db();
                let works_on_first = !matches!(placement, Placement::Right | Placement::Side);
                for first in [true, false] {
                    // The click is only on the left, so the right stays silent.
                    if !mid_side && !first {
                        continue;
                    }
                    let want = if first == works_on_first { drawn } else { 0.0 };
                    let heard = db(first, hz);
                    assert!(
                        (heard - want).abs() < 0.1 || (heard < -70.0 && want < -70.0),
                        "{shape:?} {slope_db} {placement:?} {hz} Hz: {heard} dB, drawn {want}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_dynamic_band_cuts_only_while_its_band_is_loud() {
        let mut c = chain(EffectKind::Equalizer);
        c.effects[0].bands = Some(vec![EqBand {
            range_db: -12.0,
            threshold_db: -30.0,
            ..band(EqShape::Bell, 6000.0, 0.0, 2.0)
        }]);
        assert!(c.validate().is_ok());
        let level = |c: &ChainConfig, hz: f32, amplitude: f32| {
            let mut data: Vec<f32> = (0..48_000)
                .flat_map(|i| {
                    [(i as f32 * std::f32::consts::TAU * hz / 48_000.0).sin() * amplitude; 2]
                })
                .collect();
            run(c, &mut data);
            let tail = &data[72_000..];
            20.0 * ((tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
                / (amplitude / 2f32.sqrt()))
            .log10()
        };
        // A loud sibilant tone 24 dB over the threshold is cut by the full range.
        let loud = level(&c, 6000.0, 0.5);
        assert!((loud + 12.0).abs() < 1.0, "{loud}");
        // A quiet one and a loud tone outside the band pass unchanged.
        assert!(level(&c, 6000.0, 0.005).abs() < 0.3);
        assert!(level(&c, 300.0, 0.5).abs() < 0.5);
        // Positive range turns loud parts up instead.
        c.effects[0].bands.as_mut().unwrap()[0].range_db = 6.0;
        let lifted = level(&c, 6000.0, 0.1);
        assert!((lifted - 6.0).abs() < 1.0, "{lifted}");
        c.effects[0].bands.as_mut().unwrap()[0].range_db = 40.0;
        assert!(c.validate().is_err());
    }
    #[test]
    fn compressor_knee_and_mix_gate_range_and_hold_limiter_drive() {
        let settle = |c: &ChainConfig, value: f32| {
            let mut data = vec![value; 96_000];
            run(c, &mut data);
            20.0 * data[95_999].abs().log10()
        };
        let mut compressor = chain(EffectKind::Compressor);
        compressor.effects[0].threshold_db = -20.0;
        compressor.effects[0].ratio = 4.0;
        // At the threshold a hard knee does nothing; a 12 dB knee already
        // reduces by (1/4 - 1) * 6^2 / 24 = 1.125 dB.
        let at_threshold = db_to_gain(-20.0);
        assert!((settle(&compressor, at_threshold) + 20.0).abs() < 0.05);
        compressor.effects[0].knee_db = 12.0;
        assert!((settle(&compressor, at_threshold) + 21.125).abs() < 0.05);
        // Half wet: 0.5 + 0.5 * 10^(-15/20) of the input.
        compressor.effects[0].knee_db = 0.0;
        compressor.effects[0].mix = 50.0;
        let expected = 20.0 * (0.5 + 0.5 * db_to_gain(-15.0)).log10();
        assert!((settle(&compressor, 1.0) - expected).abs() < 0.1);

        let mut gate = chain(EffectKind::Gate);
        gate.effects[0].range_db = -20.0;
        assert!((settle(&gate, 1e-4) - (-80.0 - 20.0)).abs() < 0.1);
        gate.effects[0].range_db = -100.0;
        gate.effects[0].hold_ms = 200.0;
        gate.effects[0].release_ms = 5.0;
        // 100 ms of stereo frames, then 500 ms of near silence.
        let mut burst = vec![0.5; 9_600];
        burst.extend(std::iter::repeat_n(1e-4, 48_000));
        run(&gate, &mut burst);
        // 100 ms after the burst the gate still holds; 500 ms after, it closed.
        assert!((burst[9_600 + 9_600] - 1e-4).abs() < 1e-6);
        assert!(burst[burst.len() - 1].abs() < 1e-6);

        let mut limiter = chain(EffectKind::Limiter);
        limiter.effects[0].gain_db = 12.0;
        limiter.effects[0].ceiling_db = -1.0;
        assert!((settle(&limiter, 0.1) - (-20.0 + 12.0)).abs() < 0.05);
        assert!((settle(&limiter, 0.5) + 1.0).abs() < 0.05);
    }

    /// Room tone, a cough at 0.5 s, then a vowel from 1.5 s to 2.1 s, as
    /// interleaved stereo at 48 kHz, with where the cough and the vowel are.
    fn cough_then_vowel() -> (Vec<f32>, std::ops::Range<usize>, std::ops::Range<usize>) {
        use crate::denoise::test_signals::vowel;
        use crate::denoise::tests::{cough, fan_noise};
        let mut mono = fan_noise(48_000 * 5 / 2, 0.003);
        let cough = cough(0.3);
        for (out, add) in mono[24_000..].iter_mut().zip(&cough) {
            *out += add;
        }
        let vowel = vowel(28_800, 140.0, [730.0, 1090.0, 2440.0], 0.3);
        for (out, add) in mono[72_000..].iter_mut().zip(&vowel) {
            *out += add;
        }
        let stereo = mono.iter().flat_map(|&v| [v as f32, v as f32]).collect();
        (
            stereo,
            24_000..24_000 + cough.len(),
            72_000..72_000 + vowel.len(),
        )
    }

    fn gate_chain(voice_aware: bool, suppressor_first: bool) -> ChainConfig {
        let mut effects = Vec::new();
        if suppressor_first {
            // Removes nothing, so only its voice check matters here.
            effects.push(EffectConfig {
                kind: EffectKind::NoiseSuppression,
                range_db: 0.0,
                ..Default::default()
            });
        }
        effects.push(EffectConfig {
            kind: EffectKind::Gate,
            threshold_db: -40.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            voice_aware,
            ..Default::default()
        });
        ChainConfig {
            bypassed: false,
            effects,
        }
    }

    /// Output level against input level over `frames`, in dB.
    fn gate_change_db(input: &[f32], output: &[f32], frames: std::ops::Range<usize>) -> f32 {
        let range = frames.start * 2..frames.end * 2;
        20.0 * (rms(&output[range.clone()]) / rms(&input[range])).log10()
    }

    fn run_in_device_blocks(config: &ChainConfig, data: &mut [f32]) {
        let mut processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        for block in data.chunks_mut(960) {
            processor.process(block);
        }
    }

    #[test]
    fn a_voice_aware_gate_stays_shut_for_a_cough_and_opens_for_a_voice() {
        let (input, cough, vowel) = cough_then_vowel();
        // A plain gate opens for the cough.
        let mut plain = input.clone();
        run_in_device_blocks(&gate_chain(false, false), &mut plain);
        assert!(gate_change_db(&input, &plain, cough.clone()) > -1.0);

        // Its own voice check, and the one of a suppressor before it.
        for suppressor_first in [false, true] {
            let mut output = input.clone();
            run_in_device_blocks(&gate_chain(true, suppressor_first), &mut output);
            let coughed = gate_change_db(&input, &output, cough.clone());
            assert!(
                coughed < -30.0,
                "{suppressor_first}: the cough came through at {coughed:.1} dB"
            );
            // The voice check needs a frame or two: from 30 ms in, all of it.
            let spoken = gate_change_db(&input, &output, vowel.start + 1_440..vowel.end);
            assert!(
                spoken > -0.5,
                "{suppressor_first}: the voice lost {spoken:.1} dB"
            );
            // It opened soon after the vowel started, so only its very start is cut.
            let start = gate_change_db(&input, &output, vowel.start + 960..vowel.start + 1_440);
            assert!(
                start > -3.0,
                "{suppressor_first}: 20-30 ms in: {start:.1} dB"
            );
        }
    }

    #[test]
    fn a_voice_aware_gate_hears_the_nearest_suppressor_before_it() {
        let gate = EffectConfig {
            kind: EffectKind::Gate,
            voice_aware: true,
            ..Default::default()
        };
        let suppressor = EffectConfig {
            kind: EffectKind::NoiseSuppression,
            ..Default::default()
        };
        let config = ChainConfig {
            bypassed: false,
            effects: vec![
                gate.clone(),
                suppressor.clone(),
                gate.clone(),
                EffectConfig {
                    enabled: false,
                    ..suppressor.clone()
                },
                gate.clone(),
                suppressor,
                EffectConfig {
                    voice_aware: false,
                    ..gate.clone()
                },
                gate,
            ],
        };
        let prepared = config.prepare(48_000).unwrap();
        let sources: Vec<_> = prepared.0.stages[..config.effects.len()]
            .iter()
            .filter_map(|stage| match stage {
                Stage::Gate { voice, .. } => Some(*voice),
                _ => None,
            })
            .collect();
        // No suppressor before the first, so it runs its own; a switched-off
        // suppressor doesn't count.
        assert!(
            sources
                == [
                    VoiceSource::Own(0),
                    VoiceSource::Denoiser(0),
                    VoiceSource::Denoiser(0),
                    VoiceSource::Off,
                    VoiceSource::Denoiser(1),
                ]
        );
        assert_eq!(prepared.0.detectors.len(), 1);
    }

    #[test]
    fn voice_aware_is_off_unless_asked_and_saved_only_when_on() {
        let old: EffectConfig =
            serde_json::from_str(r#"{"kind":"gate","thresholdDb":-40,"holdMs":20}"#).unwrap();
        assert!(!old.voice_aware);
        assert!(!serde_json::to_string(&old).unwrap().contains("voiceAware"));
        let aware = EffectConfig {
            voice_aware: true,
            ..old
        };
        let saved = serde_json::to_string(&aware).unwrap();
        assert!(saved.contains(r#""voiceAware":true"#));
        assert_eq!(serde_json::from_str::<EffectConfig>(&saved).unwrap(), aware);
    }

    #[test]
    fn editing_a_voice_aware_gate_keeps_it_open_through_a_word() {
        let (input, _, vowel) = cough_then_vowel();
        let config = gate_chain(true, false);
        let mut processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
        let mut output = input.clone();
        for (index, block) in output.chunks_mut(960).enumerate() {
            // Drag the threshold through the vowel, as a user would: a new
            // chain every block, so a restarted voice check would never
            // finish a frame and the gate would close.
            if index * 480 > vowel.start + 4_800 {
                let mut edited = config.clone();
                edited.effects[0].threshold_db = -40.0 - (index % 8) as f32;
                processor.replace(edited.prepare(48_000).unwrap());
            }
            processor.process(block);
        }
        let spoken = gate_change_db(&input, &output, vowel.start + 1_440..vowel.end);
        assert!(spoken > -0.5, "the voice lost {spoken:.1} dB");
    }
}
