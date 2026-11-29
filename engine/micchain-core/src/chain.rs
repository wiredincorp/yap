//! Live stereo effect chain: built-in DSP plus hosted plugin stages.
//!
//! Configuration and coefficients are prepared off-thread. Built-in stages are
//! fixed-size Copy state. Plugin stages refer to a slot whose node is installed
//! by a [`ChainUpdate`]; replaced nodes are handed back through a bounded return
//! queue so the audio thread never frees them. The live path performs no
//! allocation, locking or destruction.
use crate::dsp::db_to_gain;
use rtrb::Producer;
use serde::{Deserialize, Serialize};

pub const MAX_EFFECTS: usize = 16;

/// Bands one parametric EQ can hold.
pub const MAX_EQ_BANDS: usize = 8;

/// Largest block handed to one stage at a time. Plugin nodes size their
/// buffers and `maxSamplesPerBlock` from this.
pub const MAX_BLOCK_FRAMES: usize = 1024;

/// Fade length used when a chain is replaced, in milliseconds.
const FADE_MS: u32 = 5;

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
}

/// Filter shape of one parametric EQ band.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqShape {
    #[default]
    Bell,
    LowShelf,
    HighShelf,
    /// 12 dB/octave high-pass.
    LowCut,
    /// 12 dB/octave low-pass.
    HighCut,
    Notch,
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
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            shape: EqShape::Bell,
            enabled: true,
            frequency_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
        }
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
    pub gain_db: f32,
    pub frequency_hz: f32,
    pub q: f32,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub ceiling_db: f32,
    /// Bands of an [`EffectKind::Equalizer`]; empty is flat. `None` means the
    /// single bell described by `frequency_hz`, `gain_db` and `q`, which is
    /// how presets saved before multi-band EQ describe it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bands: Option<Vec<EqBand>>,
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
            bands: None,
            plugin: None,
        }
    }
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
            let bands = effect.bands.as_deref().unwrap_or_default();
            if bands.len() > MAX_EQ_BANDS {
                return Err(format!("an EQ holds at most {MAX_EQ_BANDS} bands"));
            }
            for band in bands {
                for (name, value, min, max) in [
                    ("band frequencyHz", band.frequency_hz, 20.0, 20_000.0),
                    ("band gainDb", band.gain_db, -30.0, 30.0),
                    ("band q", band.q, 0.1, 40.0),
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
            ] {
                if !value.is_finite() || !(min..=max).contains(&value) {
                    return Err(format!("{name} must be finite and between {min} and {max}"));
                }
            }
        }
        Ok(())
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
        let mut chain = PreparedChain {
            stages: [Stage::Bypass; MAX_EFFECTS],
            count: self.effects.len(),
        };
        if self.bypassed {
            return Ok(chain);
        }
        let rate = sample_rate as f64;
        for (slot, config) in chain.stages.iter_mut().zip(&self.effects) {
            if !config.enabled {
                continue;
            }
            let smoothing = |ms: f32| (-1.0 / (f64::from(ms) * rate / 1000.0)).exp();
            *slot = match config.kind {
                EffectKind::Plugin => match config
                    .plugin
                    .as_ref()
                    .and_then(&slot_of)
                    .filter(|slot| *slot < MAX_EFFECTS)
                {
                    Some(slot) => Stage::Plugin(slot as u8),
                    None => Stage::Bypass,
                },
                EffectKind::Gain => Stage::Gain(f64::from(db_to_gain(config.gain_db))),
                EffectKind::HighPass => Stage::Filter(Biquad::design(
                    EqShape::LowCut,
                    config.frequency_hz,
                    0.0,
                    config.q,
                    rate,
                )),
                EffectKind::Equalizer => {
                    let legacy = [EqBand {
                        shape: EqShape::Bell,
                        enabled: true,
                        frequency_hz: config.frequency_hz,
                        gain_db: config.gain_db,
                        q: config.q,
                    }];
                    let bands = config.bands.as_deref().unwrap_or(&legacy);
                    let mut eq = Equalizer {
                        bands: [Biquad::IDENTITY; MAX_EQ_BANDS],
                        shapes: [None; MAX_EQ_BANDS],
                        count: bands.len() as u8,
                    };
                    for (index, band) in bands.iter().enumerate() {
                        // Disabled bands stay in place as identity filters so
                        // the others keep their positions and histories.
                        if band.enabled {
                            eq.bands[index] = Biquad::design(
                                band.shape,
                                band.frequency_hz,
                                band.gain_db,
                                band.q,
                                rate,
                            );
                            eq.shapes[index] = Some(band.shape);
                        }
                    }
                    Stage::Eq(eq)
                }
                EffectKind::Gate => Stage::Gate {
                    threshold: f64::from(db_to_gain(config.threshold_db)),
                    attack: smoothing(config.attack_ms),
                    release: smoothing(config.release_ms),
                    gain: 0.0,
                    open: false,
                    envelope: 0.0,
                },
                EffectKind::Compressor => Stage::Compressor {
                    threshold_db: f64::from(config.threshold_db),
                    ratio: f64::from(config.ratio),
                    attack: smoothing(config.attack_ms),
                    release: smoothing(config.release_ms),
                    envelope: 0.0,
                    makeup: f64::from(db_to_gain(config.gain_db)),
                },
                EffectKind::Limiter => Stage::Limiter {
                    ceiling: f64::from(db_to_gain(config.ceiling_db)),
                    release: smoothing(config.release_ms),
                    gain: 1.0,
                },
            };
        }
        Ok(chain)
    }
}

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl Biquad {
    const IDENTITY: Self = Self {
        b: [1.0, 0.0, 0.0],
        a: [0.0, 0.0],
        z: [[0.0; 2]; 2],
    };

    /// Independently implemented RBJ "Audio EQ Cookbook" equations; see docs/M2.md.
    fn design(shape: EqShape, frequency_hz: f32, gain_db: f32, q: f32, rate: f64) -> Self {
        let omega = 2.0 * std::f64::consts::PI * f64::from(frequency_hz).min(rate * 0.45) / rate;
        let (sin, cos) = omega.sin_cos();
        let alpha = sin / (2.0 * f64::from(q));
        let a = 10.0f64.powf(f64::from(gain_db) / 40.0);
        let shelf = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match shape {
            EqShape::Bell => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            EqShape::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + shelf),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - shelf),
                (a + 1.0) + (a - 1.0) * cos + shelf,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - shelf,
            ),
            EqShape::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + shelf),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - shelf),
                (a + 1.0) - (a - 1.0) * cos + shelf,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - shelf,
            ),
            EqShape::LowCut => (
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            EqShape::HighCut => (
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            EqShape::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        };
        Self {
            b: [b0 / a0, b1 / a0, b2 / a0],
            a: [a1 / a0, a2 / a0],
            z: [[0.0; 2]; 2],
        }
    }

    fn process(&mut self, frame: &mut [f64; 2]) {
        for (sample, z) in frame.iter_mut().zip(&mut self.z) {
            let out = self.b[0] * *sample + z[0];
            z[0] = self.b[1] * *sample - self.a[0] * out + z[1];
            z[1] = self.b[2] * *sample - self.a[1] * out;
            // Avoid subnormal filter tails without changing audible samples.
            for state in z {
                if state.abs() < 1e-25 {
                    *state = 0.0;
                }
            }
            *sample = out;
        }
    }
}

/// Cascaded EQ bands; bands past `count` are never run.
#[derive(Clone, Copy)]
struct Equalizer {
    bands: [Biquad; MAX_EQ_BANDS],
    /// Shape of each enabled band, used to decide whether a rebuilt band may
    /// continue from the live band's history.
    shapes: [Option<EqShape>; MAX_EQ_BANDS],
    count: u8,
}

// Stages are inline Copy state so the audio thread never allocates or frees;
// boxing the EQ to shrink the enum would break that.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy)]
enum Stage {
    Bypass,
    /// Runs the plugin node installed in this slot.
    Plugin(u8),
    Gain(f64),
    Filter(Biquad),
    Eq(Equalizer),
    Gate {
        threshold: f64,
        attack: f64,
        release: f64,
        gain: f64,
        open: bool,
        envelope: f64,
    },
    Compressor {
        threshold_db: f64,
        ratio: f64,
        attack: f64,
        release: f64,
        envelope: f64,
        makeup: f64,
    },
    Limiter {
        ceiling: f64,
        release: f64,
        gain: f64,
    },
}

impl Stage {
    /// A control-side rebuild starts with empty histories. Continue from the
    /// live stage's history instead, including when its settings changed: a
    /// filter restarted from silence needs many milliseconds to ring up, which
    /// is heard as a dip or thump on every slider or curve drag, and a reset
    /// envelope briefly lets the full level through (or mutes) the dynamics.
    fn preserve_history(&mut self, previous: &Self) {
        match (self, previous) {
            (Self::Filter(new), Self::Filter(old)) => new.z = old.z,
            (Self::Eq(new), Self::Eq(old)) => {
                for index in 0..usize::from(new.count.min(old.count)) {
                    if new.shapes[index].is_some() && new.shapes[index] == old.shapes[index] {
                        new.bands[index].z = old.bands[index].z;
                    }
                }
            }
            (
                Self::Gate {
                    gain,
                    open,
                    envelope,
                    ..
                },
                Self::Gate {
                    gain: old_gain,
                    open: old_open,
                    envelope: old_envelope,
                    ..
                },
            ) => {
                *gain = *old_gain;
                *open = *old_open;
                *envelope = *old_envelope;
            }
            (Self::Compressor { envelope, .. }, Self::Compressor { envelope: old, .. }) => {
                *envelope = *old;
            }
            (Self::Limiter { gain, .. }, Self::Limiter { gain: old, .. }) => *gain = *old,
            _ => {}
        }
    }

    fn process(&mut self, frame: &mut [f64; 2]) {
        let peak = frame[0].abs().max(frame[1].abs());
        let gain = match self {
            Self::Bypass | Self::Plugin(_) => return,
            Self::Gain(gain) => *gain,
            Self::Filter(filter) => {
                filter.process(frame);
                return;
            }
            Self::Eq(eq) => {
                for band in &mut eq.bands[..usize::from(eq.count)] {
                    band.process(frame);
                }
                return;
            }
            Self::Gate {
                threshold,
                attack,
                release,
                gain,
                open,
                envelope,
            } => {
                let detector = if peak > *envelope { *attack } else { *release };
                *envelope = peak + detector * (*envelope - peak);
                // 6 dB hysteresis prevents chatter near the threshold.
                if *envelope >= *threshold {
                    *open = true;
                } else if *envelope < *threshold * 0.5 {
                    *open = false;
                }
                let target = if *open { 1.0 } else { 0.0 };
                let coeff = if target > *gain { *attack } else { *release };
                *gain = target + coeff * (*gain - target);
                *gain
            }
            Self::Compressor {
                threshold_db,
                ratio,
                attack,
                release,
                envelope,
                makeup,
            } => {
                let coeff = if peak > *envelope { *attack } else { *release };
                *envelope = peak + coeff * (*envelope - peak);
                let db = 20.0 * envelope.max(1e-12).log10();
                let reduction = (db - *threshold_db).max(0.0) * (1.0 / *ratio - 1.0);
                10.0f64.powf(reduction / 20.0) * *makeup
            }
            Self::Limiter {
                ceiling,
                release,
                gain,
            } => {
                let target = (*ceiling / peak.max(1e-12)).min(1.0);
                *gain = if target < *gain {
                    target
                } else {
                    target + *release * (*gain - target)
                };
                *gain
            }
        };
        for sample in frame {
            *sample *= gain;
        }
    }
}

/// Fully prepared, inline DSP state. Copy values have no heap destructor.
#[derive(Clone, Copy)]
pub struct PreparedChain {
    stages: [Stage; MAX_EFFECTS],
    count: usize,
}

impl PreparedChain {
    /// Plugin slot used at each position, so two chains can be compared.
    fn plugin_layout(&self) -> impl Iterator<Item = Option<u8>> + '_ {
        self.stages[..self.count].iter().map(|stage| match stage {
            Stage::Plugin(slot) => Some(*slot),
            _ => None,
        })
    }

    fn same_plugin_layout(&self, other: &Self) -> bool {
        self.count == other.count && self.plugin_layout().eq(other.plugin_layout())
    }

    /// Runs built-in stages `range` over one frame in f64.
    fn segment_frame(&mut self, range: std::ops::Range<usize>, input: [f32; 2]) -> [f32; 2] {
        let mut frame = input.map(|v| if v.is_finite() { f64::from(v) } else { 0.0 });
        for stage in &mut self.stages[range] {
            stage.process(&mut frame);
        }
        frame.map(|v| {
            if v.is_finite() {
                v.clamp(-1e12, 1e12) as f32
            } else {
                0.0
            }
        })
    }

    /// End of the run of built-in stages starting at `start`.
    fn segment_end(&self, start: usize) -> usize {
        self.stages[start..self.count]
            .iter()
            .position(|stage| matches!(stage, Stage::Plugin(_)))
            .map_or(self.count, |offset| start + offset)
    }
}

/// A hosted plugin instance prepared for the audio thread.
pub trait PluginNode: Send {
    /// Processes interleaved stereo in place. Called on the audio thread with
    /// at most [`MAX_BLOCK_FRAMES`] frames; must not allocate, lock or block.
    fn process(&mut self, stereo: &mut [f32]);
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
    scratch: Vec<f32>,
    retired: Option<Producer<Retired>>,
    /// Retired items that did not fit the return queue and were leaked rather
    /// than freed on the audio thread.
    leaked: u64,
}

impl ChainProcessor {
    pub fn new(chain: PreparedChain, sample_rate: u32) -> Self {
        Self {
            active: chain,
            previous: chain,
            remaining: 0,
            fade_frames: (sample_rate * FADE_MS / 1000).max(1),
            nodes: Default::default(),
            scratch: vec![0.0; MAX_BLOCK_FRAMES * 2],
            retired: None,
            leaked: 0,
        }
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
        // With the same topology, an edit to one effect must not restart every
        // filter or dynamics envelope elsewhere in the chain. Copy here, on
        // the audio thread, so the histories include the latest input block.
        if update.chain.same_plugin_layout(&self.active) {
            for (new, old) in update.chain.stages[..update.chain.count]
                .iter_mut()
                .zip(&self.active.stages[..self.active.count])
            {
                new.preserve_history(old);
            }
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
        self.previous = self.active;
        self.active = update.chain;
        self.remaining = self.fade_frames;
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
        for block in stereo.chunks_mut(MAX_BLOCK_FRAMES * 2) {
            self.process_block(block);
        }
    }

    fn process_block(&mut self, block: &mut [f32]) {
        let frames = (block.len() / 2) as u32;
        if self.remaining == 0 {
            run(&mut self.active, &mut self.nodes, block, true);
        } else if self.active.same_plugin_layout(&self.previous) {
            self.fade_segments(block);
        } else {
            let old = &mut self.scratch[..block.len()];
            old.copy_from_slice(block);
            run(&mut self.previous, &mut self.nodes, old, false);
            run(&mut self.active, &mut self.nodes, block, true);
            for (index, (new, old)) in block
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(self.scratch.as_chunks::<2>().0)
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
    fn fade_segments(&mut self, block: &mut [f32]) {
        let mut start = 0;
        while start < self.active.count {
            if let Stage::Plugin(slot) = self.active.stages[start] {
                run_plugin(&mut self.nodes, slot, block);
                start += 1;
                continue;
            }
            let end = self.active.segment_end(start);
            for (index, frame) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let input = *frame;
                let new = self.active.segment_frame(start..end, input);
                let mix = fade_mix(self.remaining, index as u32, self.fade_frames);
                *frame = if mix < 1.0 {
                    let old = self.previous.segment_frame(start..end, input);
                    [
                        old[0] + (new[0] - old[0]) * mix,
                        old[1] + (new[1] - old[1]) * mix,
                    ]
                } else {
                    new
                };
            }
            start = end;
        }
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

fn run(
    chain: &mut PreparedChain,
    nodes: &mut [Option<Box<dyn PluginNode>>; MAX_EFFECTS],
    block: &mut [f32],
    plugins: bool,
) {
    let mut start = 0;
    while start < chain.count {
        if let Stage::Plugin(slot) = chain.stages[start] {
            if plugins {
                run_plugin(nodes, slot, block);
            }
            start += 1;
            continue;
        }
        let end = chain.segment_end(start);
        for frame in block.as_chunks_mut::<2>().0 {
            *frame = chain.segment_frame(start..end, *frame);
        }
        start = end;
    }
}

fn run_plugin(nodes: &mut [Option<Box<dyn PluginNode>>; MAX_EFFECTS], slot: u8, block: &mut [f32]) {
    if let Some(node) = nodes.get_mut(usize::from(slot)).and_then(Option::as_mut) {
        node.process(block);
        // A misbehaving plugin must not poison the stages after it.
        for sample in block.iter_mut() {
            if !sample.is_finite() {
                *sample = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let (retired, returned) = rtrb::RingBuffer::new(8);
        let mut processor = ChainProcessor::new(prepared, 48_000).with_retired(retired);
        let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
        slots[3] = SlotChange::Set(node);
        processor.apply(ChainUpdate {
            chain: prepared,
            slots,
        });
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
            let mut edited = ChainProcessor::new(prepared, 48_000);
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
        let mut data = vec![0.25; 960 * 2];
        processor.process(&mut data);
        assert!((data[data.len() - 1] - 0.25).abs() < 1e-6);
        assert_eq!(processor.leaked(), 0);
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
}
