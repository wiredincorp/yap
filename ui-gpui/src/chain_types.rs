//! Wire-compatible effect chain types matching `engine/micchain-core/src/chain.rs`
//! so `yap-gpui` stays lean without linking `tract-onnx` / `deep-filter-rt`.

use serde::{Deserialize, Serialize};
pub use yap_eq_design::{EqShape, Placement};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectKind {
    Gain,
    HighPass,
    Equalizer,
    Gate,
    Compressor,
    Limiter,
    Plugin,
    NoiseSuppression,
    Pitch,
    Tune,
}

/// What a key is made of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scale {
    Major,
    Minor,
    MajorPentatonic,
    MinorPentatonic,
    Blues,
    #[default]
    Chromatic,
}

/// The settings of a Tune effect. Notes are one bit each, C first.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TuneConfig {
    pub speed_ms: f32,
    /// Semitones above C.
    pub tonic: u8,
    pub scale: Scale,
    /// The notes it pulls to.
    pub notes: u16,
    /// Notes that pass as they are sung.
    pub through: u16,
    /// The user hears a quick version, and others a careful one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub two_versions: bool,
}

impl Default for TuneConfig {
    fn default() -> Self {
        Self {
            speed_ms: 12.0,
            tonic: 0,
            scale: Scale::Chromatic,
            notes: 0x0fff,
            through: 0,
            two_versions: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EqBand {
    pub shape: EqShape,
    pub enabled: bool,
    pub frequency_hz: f32,
    pub gain_db: f32,
    pub q: f32,
    pub slope_db: f32,
    pub range_db: f32,
    pub threshold_db: f32,
    #[serde(skip_serializing_if = "Placement::is_stereo")]
    pub placement: Placement,
}

impl EqBand {
    /// Whether its gain follows the level.
    pub fn is_dynamic(&self) -> bool {
        self.range_db != 0.0 && self.shape.can_be_dynamic()
    }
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginRef {
    pub id: String,
    pub path: String,
    pub class_id: String,
    pub name: String,
    pub vendor: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EffectConfig {
    pub kind: EffectKind,
    pub enabled: bool,
    pub gain_db: f32,
    pub frequency_hz: f32,
    pub q: f32,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub ceiling_db: f32,
    pub slope_db: f32,
    pub knee_db: f32,
    pub mix: f32,
    pub range_db: f32,
    pub hold_ms: f32,
    #[serde(skip_serializing_if = "is_false")]
    pub inline: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub high_quality: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub voice_aware: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bands: Option<Vec<EqBand>>,
    /// The level of a whole EQ, such as a headphone correction's preamp.
    #[serde(skip_serializing_if = "is_zero")]
    pub output_db: f32,
    /// How far a pitch effect moves it; 12 is an octave.
    #[serde(skip_serializing_if = "is_zero")]
    pub semitones: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tune: Option<TuneConfig>,
    /// A name of its own, such as the headphones a correction is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginRef>,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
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
            tune: None,
            label: None,
            plugin: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChainConfig {
    pub bypassed: bool,
    pub effects: Vec<EffectConfig>,
}
