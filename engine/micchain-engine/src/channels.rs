//! Channels: the strips of yap's mixer besides the microphone. The
//! soundboard, groups of apps and a second input each have a level, a mute,
//! a meter and, optionally, a chain of built-in effects of their own. The
//! audio side is `micchain_core::mix`; this side keeps the settings (in
//! `channels.json`, beside the settings file), hands them to the mix and runs
//! the second input's recording. See `docs/adr/0001-mixer-channels.md`.
//!
//! The microphone and each channel also have a level in each of the two
//! mixes, the stream and the monitor (`docs/adr/0002-monitor-and-stream-mix.md`).
//! A level not set yet is the channel kind's default, which is the routing
//! yap had before the mixes: so files from before them keep their meaning.
//!
//! The user can add up to [`mix::MAX_MIXES`] mixes of their own (roadmap F7),
//! such as a chat mix and a recording, each with a level for the microphone
//! and each channel and one or more outputs. Until yap's own driver (M6) an
//! output is a virtual cable, and a cable carries one mix: Windows would add
//! two mixes played into it together. The audio controller opens the
//! outputs (`audio::mixes`); this side keeps the mixes and their levels.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use micchain_core::apps::AppCapture;
use micchain_core::chain::{ChainConfig, EffectKind};
use micchain_core::mix::{self, Bus, MixLevels, SourceHandle};
use serde::{Deserialize, Serialize};

use crate::once::{self, Heard, Held, Place};

/// App channels at most, the default one included: each shared app has one (see
/// `app_strips`). With the soundboard and the second input that is the mix's
/// channel limit.
pub const MAX_GROUPS: usize = mix::MAX_CHANNELS - 2;
/// The highest level, as a linear gain (+12 dB); the app shows 0 to 200 %.
pub const MAX_LEVEL: f32 = 4.0;
/// The ID of the group apps are in unless they are put in another.
pub const DEFAULT_GROUP: &str = "apps";
const SOUNDBOARD_ID: &str = "soundboard";
const INPUT_ID: &str = "input2";
/// The ID that sets the microphone's mix levels with [`Channels::set`].
pub const MIC_ID: &str = "mic";
/// The second input's source in the mix.
const INPUT_SOURCE: u64 = 0x7961_7032_696e_7075;
const FILE_VERSION: u32 = 1;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What every channel has: a level, a mute and a chain of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Strip {
    /// Linear gain, 0 to [`MAX_LEVEL`].
    pub level: f32,
    pub muted: bool,
    /// Built-in effects; empty for none.
    pub chain: ChainConfig,
    /// Its level in the stream, 0 to 1, after `level`; absent: 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<f32>,
    /// Its level in the monitor, 0 to 1, after `level`; absent: its kind's
    /// default (see [`Kind::default_mix`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<f32>,
}

impl Default for Strip {
    fn default() -> Self {
        Self {
            level: 1.0,
            muted: false,
            chain: ChainConfig::default(),
            stream: None,
            monitor: None,
        }
    }
}

/// The microphone's level in each mix, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MicMix {
    pub stream: f32,
    pub monitor: f32,
}

impl Default for MicMix {
    fn default() -> Self {
        Self {
            stream: 1.0,
            monitor: 1.0,
        }
    }
}

impl MicMix {
    fn levels(self) -> MixLevels {
        MixLevels {
            stream: self.stream,
            monitor: self.monitor,
        }
        .clamped()
    }
}

/// A group of apps: the default one, or one the user added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppGroup {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub strip: Strip,
}

impl Default for AppGroup {
    fn default() -> Self {
        Self {
            id: DEFAULT_GROUP.to_owned(),
            name: "App audio".to_owned(),
            strip: Strip::default(),
        }
    }
}

/// How long the second input's sound waits before it plays. The input runs
/// on its own clock, so its sound arrives in bursts and drifts; a longer wait
/// rides that out, a shorter one is heard sooner. A choice between delay and
/// stability, so it is the user's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputBuffer {
    /// 15 ms: quickest; may crackle on a busy machine or a slow driver.
    Quick,
    /// 25 ms.
    Balanced,
    /// 40 ms, like app audio: the safe default.
    #[default]
    Steady,
}

impl InputBuffer {
    pub fn ms(self) -> u32 {
        match self {
            Self::Quick => 15,
            Self::Balanced => 25,
            Self::Steady => 40,
        }
    }
}

/// A second recording device mixed in, such as a second microphone or an
/// instrument. Windows converts it to stereo at the microphone path's rate.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SecondInput {
    pub enabled: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub buffer: InputBuffer,
    #[serde(flatten)]
    pub strip: Strip,
}

/// Everything `channels.json` keeps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelSettings {
    pub version: u32,
    /// The soundboard's mute and chain. Its level is the soundboard volume,
    /// which the app keeps with the soundboard (`sounds.volume`).
    pub soundboard: Strip,
    /// The default group first, then the user's.
    pub groups: Vec<AppGroup>,
    pub input2: SecondInput,
    /// The microphone's level in each mix.
    pub mic: MicMix,
    /// The user's own mixes, besides the stream and the monitor. Not written
    /// while there are none, so files stay as they were.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mixes: Vec<UserMix>,
}

impl Default for ChannelSettings {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            soundboard: Strip::default(),
            groups: vec![AppGroup::default()],
            input2: SecondInput::default(),
            mic: MicMix::default(),
            mixes: Vec::new(),
        }
    }
}

/// Outputs one mix may have.
pub const MAX_MIX_DEVICES: usize = 4;

/// A playback device a mix plays on: usually a virtual cable that an app
/// such as a recorder or a chat app uses as its microphone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MixDevice {
    pub device_id: String,
    /// Its name when it was picked, to show while it is missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

/// One of the user's mixes: its name, the microphone's and each channel's
/// level in it, whether it is muted and where it plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserMix {
    pub id: String,
    pub name: String,
    /// Silences its outputs; its levels stay.
    pub muted: bool,
    /// The microphone (the whole chain) in it, 0 to 1.
    pub mic: f32,
    /// Each channel's level in it by channel ID, 0 to 1, after the channel's
    /// own level. A channel not listed is not in it.
    pub levels: BTreeMap<String, f32>,
    pub outputs: Vec<MixDevice>,
}

impl Default for UserMix {
    /// A new mix has the voice alone: nothing else is sent anywhere new
    /// until the user raises it.
    fn default() -> Self {
        Self {
            id: String::new(),
            name: "Mix".to_owned(),
            muted: false,
            mic: 1.0,
            levels: BTreeMap::new(),
            outputs: Vec::new(),
        }
    }
}

/// A level in one of the user's mixes from a file: within 0 to 1, 0 when
/// it is not a number.
fn send_level(level: f32) -> f32 {
    if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

impl UserMix {
    /// Levels in range, a name, and outputs that are devices.
    fn sanitize(&mut self) {
        self.mic = send_level(self.mic);
        for level in self.levels.values_mut() {
            *level = send_level(*level);
        }
        self.name = self.name.trim().chars().take(40).collect();
        if self.name.is_empty() {
            self.name = "Mix".to_owned();
        }
        let mut outputs: Vec<MixDevice> = Vec::new();
        for output in std::mem::take(&mut self.outputs) {
            if !output.device_id.trim().is_empty()
                && !outputs
                    .iter()
                    .any(|o| o.device_id.eq_ignore_ascii_case(&output.device_id))
            {
                outputs.push(output);
            }
        }
        outputs.truncate(MAX_MIX_DEVICES);
        self.outputs = outputs;
    }
}

impl ChannelSettings {
    /// Makes a loaded file safe to use: the default group first, levels in
    /// range, at most [`MAX_GROUPS`] groups and only chains a channel may run.
    fn sanitize(&mut self) {
        self.version = FILE_VERSION;
        let mix = self.mic.levels();
        self.mic = MicMix {
            stream: mix.stream,
            monitor: mix.monitor,
        };
        let mut groups: Vec<AppGroup> = Vec::new();
        for group in std::mem::take(&mut self.groups) {
            if group.id.trim().is_empty() || groups.iter().any(|g| g.id == group.id) {
                continue;
            }
            groups.push(group);
        }
        match groups.iter().position(|g| g.id == DEFAULT_GROUP) {
            Some(0) => {}
            Some(index) => {
                let group = groups.remove(index);
                groups.insert(0, group);
            }
            None => groups.insert(0, AppGroup::default()),
        }
        groups.truncate(MAX_GROUPS);
        self.groups = groups;
        let kinds = [
            (&mut self.soundboard, Kind::Soundboard),
            (&mut self.input2.strip, Kind::Input),
        ];
        for (strip, kind) in kinds {
            strip.sanitize(kind);
        }
        for group in &mut self.groups {
            group.strip.sanitize(Kind::Apps);
            if group.name.trim().is_empty() {
                group.name = "Apps".to_owned();
            }
        }
        // At most `MAX_MIXES` mixes with distinct IDs; a device plays one mix
        // (the first that names it), and all mixes have at most
        // `MAX_MIX_OUTPUTS` outputs between them.
        let mut mixes: Vec<UserMix> = Vec::new();
        let mut outputs = 0;
        for mut user_mix in std::mem::take(&mut self.mixes) {
            if mixes.len() == mix::MAX_MIXES {
                break;
            }
            if user_mix.id.trim().is_empty() || mixes.iter().any(|m| m.id == user_mix.id) {
                continue;
            }
            user_mix.sanitize();
            user_mix.outputs.retain(|output| {
                let taken = mixes.iter().any(|m| {
                    m.outputs
                        .iter()
                        .any(|o| o.device_id.eq_ignore_ascii_case(&output.device_id))
                });
                let room = outputs < MAX_MIX_OUTPUTS;
                if !taken && room {
                    outputs += 1;
                }
                !taken && room
            });
            mixes.push(user_mix);
        }
        self.mixes = mixes;
    }

    /// The channel IDs a mix can have a level for, with their keys in the mix.
    fn channel_keys(&self) -> Vec<(String, u64)> {
        let mut keys = vec![(SOUNDBOARD_ID.to_owned(), mix::SOUNDBOARD)];
        for group in &self.groups {
            keys.push((group.id.clone(), group_key(Some(&group.id))));
        }
        keys.push((INPUT_ID.to_owned(), mix::SECOND_INPUT));
        keys
    }
}

/// Outputs of the user's mixes at once, between them all.
pub use micchain_core::passthrough::MAX_MIX_OUTPUTS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Soundboard,
    Apps,
    Input,
}

impl Kind {
    /// The mixes a channel of this kind is heard in until the user says
    /// otherwise: the stream always; the monitor for the soundboard and the
    /// second input, not for app groups, which the user already hears.
    pub fn default_mix(self) -> MixLevels {
        match self {
            Self::Apps => MixLevels::STREAM,
            Self::Soundboard | Self::Input => MixLevels::BOTH,
        }
    }
}

/// A mix level from a file: kept within 0 to 1, or dropped (the default) when
/// it is not a number.
fn mix_level(level: Option<f32>) -> Option<f32> {
    level.filter(|l| l.is_finite()).map(|l| l.clamp(0.0, 1.0))
}

impl Strip {
    /// Its level in each mix: the ones set, the kind's default for the rest.
    pub fn mix(&self, kind: Kind) -> MixLevels {
        let default = kind.default_mix();
        MixLevels {
            stream: self.stream.unwrap_or(default.stream),
            monitor: self.monitor.unwrap_or(default.monitor),
        }
        .clamped()
    }

    fn sanitize(&mut self, kind: Kind) {
        if !self.level.is_finite() {
            self.level = 1.0;
        }
        self.level = self.level.clamp(0.0, MAX_LEVEL);
        self.stream = mix_level(self.stream);
        self.monitor = mix_level(self.monitor);
        if check_chain(&self.chain, kind).is_err() {
            self.chain = ChainConfig::default();
        }
    }
}

/// Checks a chain for a channel: valid, built-in effects only, and noise
/// suppression only on the second input, which is a voice. On music, a game
/// or a sound effect it would take most of the sound away.
pub fn check_chain(chain: &ChainConfig, kind: Kind) -> Result<(), String> {
    chain.validate()?;
    for effect in &chain.effects {
        match effect.kind {
            EffectKind::Plugin => {
                return Err("plugins can only be used on the microphone chain".to_owned());
            }
            EffectKind::NoiseSuppression if kind != Kind::Input => {
                return Err(
                    "noise suppression can only be used on a microphone or the second input"
                        .to_owned(),
                );
            }
            EffectKind::Tune if kind != Kind::Input => {
                return Err("Tune can only be used on a microphone or the second input".to_owned());
            }
            _ => {}
        }
    }
    Ok(())
}

/// The mix's channel for an app group.
pub fn group_key(id: Option<&str>) -> u64 {
    match id {
        None | Some(DEFAULT_GROUP) | Some("") => mix::APPS,
        // The high bit keeps clear of the mix's fixed channel keys.
        Some(id) => crate::sounds::key(&format!("group:{id}")) | (1 << 63),
    }
}

/// Its levels without the mixes it is held back from.
fn let_through(mut mix: MixLevels, held: Option<&Held>) -> MixLevels {
    if let Some(held) = held {
        if held.stream.is_some() {
            mix.stream = 0.0;
        }
        if held.monitor.is_some() {
            mix.monitor = 0.0;
        }
    }
    mix
}

/// The levels a channel joins the bus at. An app's is in no mix until it is
/// known which ones it is held back from.
fn first_mix(kind: Kind, strip: &Strip) -> MixLevels {
    match kind {
        Kind::Apps => MixLevels {
            stream: 0.0,
            monitor: 0.0,
        },
        Kind::Soundboard | Kind::Input => strip.mix(kind),
    }
}

/// A channel for the app: its settings, what it is doing and its meter.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelInfo {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub level: f32,
    pub muted: bool,
    pub chain: ChainConfig,
    /// Its level in the stream (the main output), 0 to 1.
    pub stream: f32,
    /// Its level in the monitor, 0 to 1.
    pub monitor: f32,
    /// The monitor hears it (`monitor` above 0, not held), for older apps.
    pub monitored: bool,
    /// The mixes it is kept out of for now, whatever its levels there,
    /// because their listeners hear it already (see `once`).
    #[serde(skip_serializing_if = "Held::is_empty")]
    pub held: Held,
    /// The highest peak since the last look, linear, after level and mute.
    pub peak: f32,
    /// The second input only: on, its device, how long it waits, whether it
    /// records now and why not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buffer: Option<InputBuffer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buffer_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A change to one channel, or with the ID [`MIC_ID`] to the microphone's
/// mix levels (only `stream` and `monitor`); absent fields are left alone.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ChannelPatch {
    pub id: String,
    pub name: Option<String>,
    pub level: Option<f32>,
    pub muted: Option<bool>,
    pub chain: Option<ChainConfig>,
    /// Its level in the stream and in the monitor, 0 to 1.
    pub stream: Option<f32>,
    pub monitor: Option<f32>,
    /// The second input only.
    pub enabled: Option<bool>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub buffer: Option<InputBuffer>,
}

/// One of the user's mixes for the app: its settings and how each output is doing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MixInfo {
    pub id: String,
    pub name: String,
    pub muted: bool,
    pub mic: f32,
    pub levels: BTreeMap<String, f32>,
    pub outputs: Vec<MixOutputState>,
}

/// An output of one of the user's mixes, as the audio controller last found it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MixOutputState {
    pub device_id: String,
    pub device_name: Option<String>,
    /// It plays now.
    pub running: bool,
    /// Why it does not, while audio runs.
    pub error: Option<String>,
    /// Measured delay from the microphone to it, in ms, once known.
    pub latency_ms: Option<f32>,
    /// For a virtual cable: the endpoint ID of the recording device apps pick
    /// to hear the mix.
    pub recording_id: Option<String>,
}

/// What the audio controller found for one output (see [`Channels::report_outputs`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutputReport {
    pub mix_id: String,
    pub device_id: String,
    pub running: bool,
    pub error: Option<String>,
    pub latency_ms: Option<f32>,
    pub recording_id: Option<String>,
}

/// An output the audio controller should play while audio runs.
#[derive(Debug, Clone, PartialEq)]
pub struct WantedOutput {
    /// Stable for this mix and device, so a running output is kept.
    pub key: u64,
    pub mix_id: String,
    pub slot: usize,
    pub device_id: String,
    pub muted: bool,
}

/// A change to one of the user's mixes; absent fields are left alone.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MixPatch {
    pub id: String,
    pub name: Option<String>,
    pub muted: Option<bool>,
    /// The microphone in it, 0 to 1.
    pub mic: Option<f32>,
    /// Levels to change by channel ID, 0 to 1; channels not named keep theirs.
    pub levels: Option<BTreeMap<String, f32>>,
    /// Where it plays, replacing the list.
    pub outputs: Option<Vec<MixDevice>>,
}

struct RunningInput {
    capture: AppCapture,
    handle: SourceHandle,
    device_id: String,
    buffer: InputBuffer,
}

struct State {
    settings: ChannelSettings,
    input: Option<RunningInput>,
    input_error: Option<String>,
    /// Which of the bus's mix slots each of the user's mixes has, by ID.
    slots: [Option<String>; mix::MAX_MIXES],
    /// The outputs as the audio controller last found them.
    outputs: Vec<OutputReport>,
    /// Where the shared apps play and where yap is heard, at the last look.
    places: Vec<Place>,
    heard: Heard,
    /// Channels of apps shared since that look: not in the monitor until it
    /// is known whether the user hears them already.
    unseen: HashSet<String>,
}

impl State {
    /// What is kept out of which mix now, by channel (see `once`).
    fn held(&self) -> HashMap<String, Held> {
        let mut held = once::decide(&self.places, &self.heard, &self.settings);
        for id in &self.unseen {
            let entry = held.entry(id.clone()).or_default();
            entry.monitor.get_or_insert(once::Reason::Direct);
        }
        held
    }

    fn slot(&self, id: &str) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.as_deref() == Some(id))
    }
}

pub struct Channels {
    state: Mutex<State>,
    path: Option<PathBuf>,
    bus: &'static Bus,
}

impl Channels {
    /// Channels in a mix of their own, kept in memory.
    #[cfg(test)]
    pub fn for_test() -> Self {
        Self::with_bus(None, Box::leak(Box::new(Bus::new())))
    }

    /// Loads `path` (missing or unreadable: the defaults) and applies it to
    /// the process's mix.
    pub fn open(path: Option<PathBuf>) -> Self {
        Self::with_bus(path, Bus::get())
    }

    fn with_bus(path: Option<PathBuf>, bus: &'static Bus) -> Self {
        let mut settings = path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<ChannelSettings>(&bytes).ok())
            .unwrap_or_default();
        settings.sanitize();
        let mut slots: [Option<String>; mix::MAX_MIXES] = Default::default();
        for (slot, user_mix) in slots.iter_mut().zip(&settings.mixes) {
            *slot = Some(user_mix.id.clone());
        }
        let channels = Self {
            state: Mutex::new(State {
                settings,
                input: None,
                input_error: None,
                slots,
                outputs: Vec::new(),
                places: Vec::new(),
                heard: Heard::default(),
                unseen: HashSet::new(),
            }),
            path,
            bus,
        };
        channels.apply_all();
        channels
    }

    /// Hands every channel's settings to the mix.
    fn apply_all(&self) {
        let settings = lock(&self.state).settings.clone();
        self.bus.set_mic_mix(settings.mic.levels());
        // The soundboard's level is its volume, set by the app.
        if let Some(handle) = self.bus.channel(mix::SOUNDBOARD) {
            handle.set_muted(settings.soundboard.muted);
            handle.set_mix(settings.soundboard.mix(Kind::Soundboard));
        }
        let _ = self
            .bus
            .set_channel_chain(mix::SOUNDBOARD, &settings.soundboard.chain);
        for group in &settings.groups {
            self.apply_strip(group_key(Some(&group.id)), Kind::Apps, &group.strip);
        }
        if settings.input2.enabled {
            self.apply_strip(mix::SECOND_INPUT, Kind::Input, &settings.input2.strip);
        }
        self.apply_mixes();
    }

    /// Hands the bus every app channel's level in the stream and the monitor,
    /// and all levels in the user's mixes: 0 where a channel is held back.
    /// Call after any change to a level, to which channels there are or to
    /// where apps play. The lock is kept, so the newest state is what stays.
    fn apply_mixes(&self) {
        let state = lock(&self.state);
        let settings = &state.settings;
        let held = state.held();
        for group in &settings.groups {
            if let Some(handle) = self.bus.channel(group_key(Some(&group.id))) {
                let held = held.get(&group.id);
                handle.set_mix(let_through(group.strip.mix(Kind::Apps), held));
            }
        }
        let keys = settings.channel_keys();
        for (slot, id) in state.slots.iter().enumerate() {
            let Some(user_mix) = id
                .as_deref()
                .and_then(|id| settings.mixes.iter().find(|m| m.id == id))
            else {
                continue;
            };
            self.bus.set_mic_send(slot, user_mix.mic);
            for (id, key) in &keys {
                if let Some(handle) = self.bus.channel(*key) {
                    let out = held.get(id).is_some_and(|h| h.mixes.contains(&user_mix.id));
                    let level = user_mix.levels.get(id).copied().unwrap_or(0.0);
                    handle.set_send(slot, if out { 0.0 } else { level });
                }
            }
        }
    }

    /// Takes in where the shared apps play and where yap is heard, and holds
    /// back or lets through what that changes. `None` when it could not be
    /// found out: what was known stays.
    pub fn set_places(&self, found: Option<(Vec<Place>, Heard)>) {
        {
            let mut state = lock(&self.state);
            let first = !state.unseen.is_empty();
            state.unseen.clear();
            match found {
                Some((places, heard))
                    if first || state.places != places || state.heard != heard =>
                {
                    state.places = places;
                    state.heard = heard;
                }
                None if first => {}
                _ => return,
            }
        }
        self.apply_mixes();
    }

    /// Keeps channel `id` out of the monitor until the next [`Self::set_places`].
    pub fn hold_unseen(&self, id: &str) {
        lock(&self.state).unseen.insert(id.to_owned());
        self.apply_mixes();
    }

    /// Whether an app's channel is up in any mix, so that it matters where
    /// the apps play.
    pub fn any_app_up(&self) -> bool {
        let state = lock(&self.state);
        let mixes = &state.settings.mixes;
        state.settings.groups.iter().any(|group| {
            let mix = group.strip.mix(Kind::Apps);
            let sent = |m: &UserMix| m.levels.get(&group.id).is_some_and(|level| *level > 0.0);
            !group.strip.muted
                && group.strip.level > 0.0
                && (mix.stream > 0.0 || mix.monitor > 0.0 || mixes.iter().any(sent))
        })
    }

    /// Puts the channel on the bus if it is not there, with its settings.
    fn apply_strip(&self, key: u64, kind: Kind, strip: &Strip) {
        // An app's levels come from there: some may be held back.
        let mix = first_mix(kind, strip);
        let Ok(handle) = self.bus.add_channel(key, mix) else {
            return;
        };
        if kind != Kind::Apps {
            handle.set_mix(mix);
        }
        handle.set_gain(strip.level);
        handle.set_muted(strip.muted);
        let _ = self.bus.set_channel_chain(key, &strip.chain);
    }

    fn save(&self, settings: &ChannelSettings) {
        if let Some(path) = &self.path
            && let Ok(text) = serde_json::to_vec_pretty(settings)
        {
            let temporary = path.with_extension("json.tmp");
            if std::fs::write(&temporary, text).is_ok() {
                let _ = std::fs::rename(&temporary, path);
            }
        }
    }

    pub fn settings(&self) -> ChannelSettings {
        lock(&self.state).settings.clone()
    }

    /// The microphone's level in each mix.
    pub fn mic(&self) -> MicMix {
        lock(&self.state).settings.mic
    }

    pub fn group_ids(&self) -> Vec<String> {
        let state = lock(&self.state);
        state.settings.groups.iter().map(|g| g.id.clone()).collect()
    }

    pub fn rename_group(&self, id: &str, name: &str) {
        let mut state = lock(&self.state);
        if let Some(group) = state.settings.groups.iter_mut().find(|g| g.id == id) {
            group.name = name.trim().chars().take(40).collect();
            let settings = state.settings.clone();
            drop(state);
            self.save(&settings);
        }
    }

    /// Whether `id` names an app group.
    pub fn has_group(&self, id: &str) -> bool {
        lock(&self.state)
            .settings
            .groups
            .iter()
            .any(|group| group.id == id)
    }

    /// The mixer's key for channel `id`.
    pub fn key_of(&self, id: &str) -> Result<u64, String> {
        match id {
            SOUNDBOARD_ID => Ok(mix::SOUNDBOARD),
            INPUT_ID => Ok(mix::SECOND_INPUT),
            id if self.has_group(id) => Ok(group_key(Some(id))),
            _ => Err("there is no such channel".to_owned()),
        }
    }

    /// Works out the spectrum of channel `id`, or of nothing.
    pub fn listen(&self, id: Option<&str>) -> Result<(), String> {
        self.bus.listen(id.map(|id| self.key_of(id)).transpose()?);
        Ok(())
    }

    /// The channels, each with its meter since the last look.
    pub fn list(&self) -> Vec<ChannelInfo> {
        let state = lock(&self.state);
        let settings = &state.settings;
        let mut held = state.held();
        let peak = |key: u64| self.bus.channel(key).map_or(0.0, |h| h.take_peak());
        let mut list = Vec::with_capacity(settings.groups.len() + 2);
        let plain = |id: &str, kind: Kind, name: &str, strip: &Strip, peak| {
            let mix = strip.mix(kind);
            ChannelInfo {
                id: id.to_owned(),
                kind,
                name: name.to_owned(),
                level: strip.level,
                muted: strip.muted,
                chain: strip.chain.clone(),
                stream: mix.stream,
                monitor: mix.monitor,
                monitored: mix.monitor > 0.0,
                held: Held::default(),
                peak,
                enabled: None,
                device_id: None,
                device_name: None,
                buffer: None,
                buffer_ms: None,
                running: None,
                error: None,
            }
        };
        let mut soundboard = plain(
            SOUNDBOARD_ID,
            Kind::Soundboard,
            "Soundboard",
            &settings.soundboard,
            peak(mix::SOUNDBOARD),
        );
        soundboard.level = self.bus.volume();
        list.push(soundboard);
        for group in &settings.groups {
            let mut info = plain(
                &group.id,
                Kind::Apps,
                &group.name,
                &group.strip,
                peak(group_key(Some(&group.id))),
            );
            info.held = held.remove(&group.id).unwrap_or_default();
            info.monitored &= info.held.monitor.is_none();
            list.push(info);
        }
        let input = &settings.input2;
        let mut second = plain(
            INPUT_ID,
            Kind::Input,
            "Input 2",
            &input.strip,
            if input.enabled {
                peak(mix::SECOND_INPUT)
            } else {
                0.0
            },
        );
        second.enabled = Some(input.enabled);
        second.device_id.clone_from(&input.device_id);
        second.device_name.clone_from(&input.device_name);
        second.buffer = Some(input.buffer);
        second.buffer_ms = Some(input.buffer.ms());
        second.running = Some(state.input.is_some());
        second.error.clone_from(&state.input_error);
        list.push(second);
        list
    }

    /// Changes one channel. A changed chain runs at once (crossfaded) while
    /// audio runs; a second input that should (or should no longer) record
    /// starts or stops at the next [`Channels::reconcile`].
    pub fn set(&self, patch: ChannelPatch) -> Result<(), String> {
        if let Some(level) = patch.level
            && !(level.is_finite() && (0.0..=MAX_LEVEL).contains(&level))
        {
            return Err(format!("level must be between 0 and {MAX_LEVEL}"));
        }
        for level in [patch.stream, patch.monitor].into_iter().flatten() {
            if !(level.is_finite() && (0.0..=1.0).contains(&level)) {
                return Err("a mix level must be between 0 and 1".to_owned());
            }
        }
        if patch.id == MIC_ID {
            return self.set_mic(&patch);
        }
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let settings = &mut state.settings;
        let (key, kind) = match patch.id.as_str() {
            SOUNDBOARD_ID => (mix::SOUNDBOARD, Kind::Soundboard),
            INPUT_ID => (mix::SECOND_INPUT, Kind::Input),
            id if settings.groups.iter().any(|g| g.id == id) => (group_key(Some(id)), Kind::Apps),
            _ => return Err("there is no such channel".to_owned()),
        };
        if let Some(chain) = &patch.chain {
            check_chain(chain, kind)?;
        }
        if kind != Kind::Input
            && (patch.enabled.is_some() || patch.device_id.is_some() || patch.buffer.is_some())
        {
            return Err("only the second input has a device".to_owned());
        }
        let strip = match kind {
            Kind::Soundboard => &mut settings.soundboard,
            Kind::Input => &mut settings.input2.strip,
            Kind::Apps => {
                let group = settings
                    .groups
                    .iter_mut()
                    .find(|g| g.id == patch.id)
                    .expect("found above");
                if let Some(name) = patch.name.as_deref().map(str::trim)
                    && !name.is_empty()
                {
                    group.name = name.chars().take(40).collect();
                }
                &mut group.strip
            }
        };
        if let Some(level) = patch.level {
            strip.level = level;
        }
        if let Some(muted) = patch.muted {
            strip.muted = muted;
        }
        if let Some(chain) = patch.chain {
            strip.chain = chain;
        }
        if patch.stream.is_some() {
            strip.stream = patch.stream;
        }
        if patch.monitor.is_some() {
            strip.monitor = patch.monitor;
        }
        let strip = strip.clone();
        if kind == Kind::Input {
            let input = &mut settings.input2;
            if let Some(enabled) = patch.enabled {
                input.enabled = enabled;
            }
            if let Some(id) = patch.device_id {
                let id = Some(id).filter(|id| !id.is_empty());
                if id != input.device_id {
                    input.device_id = id;
                    input.device_name = None;
                }
            }
            if let Some(name) = patch.device_name.filter(|n| !n.trim().is_empty()) {
                input.device_name = Some(name);
            }
            if let Some(buffer) = patch.buffer {
                input.buffer = buffer;
            }
            if !input.enabled {
                state.input_error = None;
            }
        }
        let settings = state.settings.clone();
        let input_on = settings.input2.enabled;
        drop(guard);
        self.save(&settings);
        match kind {
            Kind::Soundboard => {
                if let Some(handle) = self.bus.channel(key) {
                    if let Some(level) = patch.level {
                        self.bus.set_volume(level);
                    }
                    handle.set_muted(strip.muted);
                    handle.set_mix(strip.mix(kind));
                }
                self.bus.set_channel_chain(key, &strip.chain)?;
            }
            Kind::Input if !input_on => {
                self.stop_input();
                self.bus.remove_channel(key);
            }
            _ => {
                let handle = self.bus.add_channel(key, first_mix(kind, &strip))?;
                if kind != Kind::Apps {
                    handle.set_mix(strip.mix(kind));
                }
                handle.set_gain(strip.level);
                handle.set_muted(strip.muted);
                self.bus.set_channel_chain(key, &strip.chain)?;
            }
        }
        // An app's levels, and those in the user's mixes of a channel that
        // just joined the bus.
        self.apply_mixes();
        Ok(())
    }

    /// Sets the microphone's mix levels from a patch with the ID [`MIC_ID`].
    fn set_mic(&self, patch: &ChannelPatch) -> Result<(), String> {
        if patch.name.is_some()
            || patch.level.is_some()
            || patch.muted.is_some()
            || patch.chain.is_some()
            || patch.enabled.is_some()
            || patch.device_id.is_some()
            || patch.device_name.is_some()
            || patch.buffer.is_some()
        {
            return Err(
                "the mic here has only its mix levels; its effects and mute are on the Mic page"
                    .to_owned(),
            );
        }
        let mut state = lock(&self.state);
        let mic = &mut state.settings.mic;
        if let Some(stream) = patch.stream {
            mic.stream = stream;
        }
        if let Some(monitor) = patch.monitor {
            mic.monitor = monitor;
        }
        let levels = mic.levels();
        let settings = state.settings.clone();
        drop(state);
        self.bus.set_mic_mix(levels);
        self.save(&settings);
        Ok(())
    }

    /// Adds an app group named `name`; returns its ID.
    /// `like` names one whose levels, mute and effects it starts with.
    pub fn add_group(&self, name: &str, like: Option<&str>) -> Result<String, String> {
        let name: String = name.trim().chars().take(40).collect();
        if name.is_empty() {
            return Err("name the group".to_owned());
        }
        let mut state = lock(&self.state);
        if state.settings.groups.len() >= MAX_GROUPS {
            return Err(format!("yap has room for {MAX_GROUPS} app channels"));
        }
        let id = (1..)
            .map(|n| format!("group-{n}"))
            .find(|id| !state.settings.groups.iter().any(|g| &g.id == id))
            .expect("a free ID");
        let strip = state
            .settings
            .groups
            .iter()
            .find(|g| Some(g.id.as_str()) == like)
            .map_or_else(Strip::default, |g| g.strip.clone());
        state.settings.groups.push(AppGroup {
            id: id.clone(),
            name,
            strip: strip.clone(),
        });
        for user_mix in &mut state.settings.mixes {
            if let Some(level) = like.and_then(|like| user_mix.levels.get(like)).copied() {
                user_mix.levels.insert(id.clone(), level);
            }
        }
        let settings = state.settings.clone();
        drop(state);
        if let Err(error) = self
            .bus
            .add_channel(group_key(Some(&id)), first_mix(Kind::Apps, &strip))
        {
            lock(&self.state).settings.groups.retain(|g| g.id != id);
            return Err(error);
        }
        self.apply_strip(group_key(Some(&id)), Kind::Apps, &strip);
        self.apply_mixes();
        self.save(&settings);
        Ok(id)
    }

    /// Removes an app group. Its apps go back to the default group (the app
    /// audio side moves them; see `AppAudio::forget_group`).
    pub fn remove_group(&self, id: &str) -> Result<(), String> {
        if id == DEFAULT_GROUP {
            return Err("the default group stays".to_owned());
        }
        let mut state = lock(&self.state);
        let before = state.settings.groups.len();
        state.settings.groups.retain(|g| g.id != id);
        if state.settings.groups.len() == before {
            return Err("there is no such group".to_owned());
        }
        for user_mix in &mut state.settings.mixes {
            user_mix.levels.remove(id);
        }
        let settings = state.settings.clone();
        drop(state);
        self.bus.remove_channel(group_key(Some(id)));
        self.save(&settings);
        Ok(())
    }

    /// Puts the group `from` into `into`, for both have the sound of one app.
    /// Each level is the louder of the two; `from` counts as `by` as loud.
    pub fn merge_group(&self, from: &str, into: &str, by: f32) {
        let mut state = lock(&self.state);
        let settings = &mut state.settings;
        let strip = |id: &str| {
            let group = settings.groups.iter().find(|g| g.id == id);
            group.map(|g| g.strip.clone())
        };
        let (Some(old), Some(mut new)) = (strip(from), strip(into)) else {
            return;
        };
        let loud = |strip: &Strip| if strip.muted { 0.0 } else { strip.level };
        let (old_loud, new_loud) = (loud(&old) * by, loud(&new));
        if new.level <= 0.0 {
            new.level = 1.0;
        }
        let base = new.level;
        let louder = |a: f32, b: f32| {
            (a * old_loud / base)
                .max(b * new_loud / base)
                .clamp(0.0, 1.0)
        };
        let (was, is) = (old.mix(Kind::Apps), new.mix(Kind::Apps));
        new.muted &= old.muted;
        if !new.muted {
            new.stream = Some(louder(was.stream, is.stream));
            new.monitor = Some(louder(was.monitor, is.monitor));
        }
        if new.chain.effects.is_empty() {
            new.chain = old.chain;
        }
        for user_mix in &mut settings.mixes {
            let was = user_mix.levels.remove(from).unwrap_or(0.0);
            let level = user_mix.levels.entry(into.to_owned()).or_insert(0.0);
            if !new.muted {
                *level = louder(was, *level);
            }
        }
        settings.groups.retain(|g| g.id != from);
        if let Some(group) = settings.groups.iter_mut().find(|g| g.id == into) {
            group.strip = new.clone();
        }
        let settings = settings.clone();
        drop(state);
        self.bus.remove_channel(group_key(Some(from)));
        self.apply_strip(group_key(Some(into)), Kind::Apps, &new);
        self.apply_mixes();
        self.save(&settings);
    }

    // ---- The user's mixes ---------------------------------------------------------

    /// The user's mixes, each with how its outputs are doing.
    pub fn mixes(&self) -> Vec<MixInfo> {
        let state = lock(&self.state);
        // While audio is stopped nothing plays, whatever was last reported.
        let live = self.bus.rate().is_some();
        let reports: &[OutputReport] = if live { &state.outputs } else { &[] };
        state
            .settings
            .mixes
            .iter()
            .map(|user_mix| MixInfo {
                id: user_mix.id.clone(),
                name: user_mix.name.clone(),
                muted: user_mix.muted,
                mic: user_mix.mic,
                levels: user_mix.levels.clone(),
                outputs: user_mix
                    .outputs
                    .iter()
                    .map(|output| {
                        let report = reports.iter().find(|report| {
                            report.mix_id == user_mix.id
                                && report.device_id.eq_ignore_ascii_case(&output.device_id)
                        });
                        MixOutputState {
                            device_id: output.device_id.clone(),
                            device_name: output.device_name.clone(),
                            running: report.is_some_and(|r| r.running),
                            error: report.and_then(|r| r.error.clone()),
                            latency_ms: report.and_then(|r| r.latency_ms),
                            recording_id: report.and_then(|r| r.recording_id.clone()),
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    /// Adds a mix named `name` with the voice alone in it and no outputs yet;
    /// returns its ID.
    pub fn add_mix(&self, name: &str) -> Result<String, String> {
        let name: String = name.trim().chars().take(40).collect();
        if name.is_empty() {
            return Err("name the mix".to_owned());
        }
        let mut state = lock(&self.state);
        let Some(slot) = state.slots.iter().position(Option::is_none) else {
            return Err(format!(
                "yap has room for {} mixes of your own",
                mix::MAX_MIXES
            ));
        };
        let id = (1..)
            .map(|n| format!("mix-{n}"))
            .find(|id| !state.settings.mixes.iter().any(|m| &m.id == id))
            .expect("a free ID");
        // The slot starts from nothing, whatever a removed mix left in it.
        self.bus.clear_slot(slot);
        state.settings.mixes.push(UserMix {
            id: id.clone(),
            name,
            ..UserMix::default()
        });
        state.slots[slot] = Some(id.clone());
        let settings = state.settings.clone();
        drop(state);
        self.apply_mixes();
        self.save(&settings);
        Ok(id)
    }

    /// Removes a mix. Its outputs stop at the audio controller's next look.
    pub fn remove_mix(&self, id: &str) -> Result<(), String> {
        let mut state = lock(&self.state);
        let before = state.settings.mixes.len();
        state.settings.mixes.retain(|m| m.id != id);
        if state.settings.mixes.len() == before {
            return Err("there is no such mix".to_owned());
        }
        if let Some(slot) = state.slot(id) {
            state.slots[slot] = None;
            self.bus.clear_slot(slot);
        }
        state.outputs.retain(|report| report.mix_id != id);
        let settings = state.settings.clone();
        drop(state);
        self.save(&settings);
        Ok(())
    }

    /// Changes one of the user's mixes. A device that plays another mix is
    /// refused: one cable carries one mix until yap's own driver.
    pub fn set_mix(&self, patch: MixPatch) -> Result<(), String> {
        let in_range = |level: f32| level.is_finite() && (0.0..=1.0).contains(&level);
        if patch.mic.is_some_and(|level| !in_range(level))
            || patch
                .levels
                .as_ref()
                .is_some_and(|levels| levels.values().any(|&level| !in_range(level)))
        {
            return Err("a mix level must be between 0 and 1".to_owned());
        }
        let mut state = lock(&self.state);
        let settings = &mut state.settings;
        let known: Vec<String> = settings
            .channel_keys()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        if let Some(levels) = &patch.levels
            && let Some(unknown) = levels.keys().find(|id| !known.contains(id))
        {
            return Err(format!("there is no channel \"{unknown}\""));
        }
        let index = settings
            .mixes
            .iter()
            .position(|m| m.id == patch.id)
            .ok_or("there is no such mix")?;
        if let Some(outputs) = &patch.outputs {
            let mut chosen: Vec<&MixDevice> = Vec::new();
            for output in outputs {
                if output.device_id.trim().is_empty() {
                    return Err("choose a device for each output".to_owned());
                }
                if chosen
                    .iter()
                    .any(|o| o.device_id.eq_ignore_ascii_case(&output.device_id))
                {
                    continue;
                }
                if let Some(other) = settings.mixes.iter().enumerate().find_map(|(at, m)| {
                    (at != index
                        && m.outputs
                            .iter()
                            .any(|o| o.device_id.eq_ignore_ascii_case(&output.device_id)))
                    .then_some(&m.name)
                }) {
                    let name = output.device_name.as_deref().unwrap_or("That device");
                    return Err(format!(
                        "{name} already plays {other}. A cable carries one mix: Windows would add the two together. Pick another cable."
                    ));
                }
                chosen.push(output);
            }
            if chosen.len() > MAX_MIX_DEVICES {
                return Err(format!("a mix plays on at most {MAX_MIX_DEVICES} outputs"));
            }
            let others: usize = settings
                .mixes
                .iter()
                .enumerate()
                .filter(|(at, _)| *at != index)
                .map(|(_, m)| m.outputs.len())
                .sum();
            if others + chosen.len() > MAX_MIX_OUTPUTS {
                return Err(format!(
                    "yap plays at most {MAX_MIX_OUTPUTS} mix outputs between all mixes"
                ));
            }
        }
        let user_mix = &mut settings.mixes[index];
        if let Some(name) = patch.name.as_deref().map(str::trim)
            && !name.is_empty()
        {
            user_mix.name = name.chars().take(40).collect();
        }
        if let Some(muted) = patch.muted {
            user_mix.muted = muted;
        }
        if let Some(mic) = patch.mic {
            user_mix.mic = mic;
        }
        if let Some(levels) = patch.levels {
            user_mix.levels.extend(levels);
        }
        if let Some(outputs) = patch.outputs {
            user_mix.outputs = outputs;
            user_mix.sanitize();
        }
        let settings = state.settings.clone();
        drop(state);
        self.apply_mixes();
        self.save(&settings);
        Ok(())
    }

    /// The outputs the user's mixes should play on while audio runs, or
    /// `None` while another request holds the channels (starting the second
    /// input can take a moment): never waits.
    pub fn try_wanted_outputs(&self) -> Option<Vec<WantedOutput>> {
        let state = match self.state.try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        let wanted = state
            .settings
            .mixes
            .iter()
            .filter_map(|user_mix| Some((user_mix, state.slot(&user_mix.id)?)))
            .flat_map(|(user_mix, slot)| {
                user_mix.outputs.iter().map(move |output| WantedOutput {
                    key: crate::sounds::key(&format!(
                        "mix:{}:{}",
                        user_mix.id,
                        output.device_id.to_lowercase()
                    )),
                    mix_id: user_mix.id.clone(),
                    slot,
                    device_id: output.device_id.clone(),
                    muted: user_mix.muted,
                })
            })
            .collect();
        Some(wanted)
    }

    /// Keeps what the audio controller found for each output; an output it
    /// did not mention is not running. Empty while audio is stopped. Never
    /// waits: false when the channels are busy, to try again later.
    pub fn try_report_outputs(&self, reports: &[OutputReport]) -> bool {
        let mut state = match self.state.try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return false,
        };
        state.outputs = reports.to_vec();
        true
    }

    fn stop_input(&self) {
        let running = lock(&self.state).input.take();
        if let Some(running) = running {
            self.bus.detach(running.handle.key);
            drop(running);
        }
    }

    /// Sends chains made for another rate again, and starts or stops the
    /// second input's recording to match its settings and the path. Blocks
    /// on Windows; call it away from the async runtime.
    pub fn reconcile(&self) {
        self.bus.refresh_chains();
        let rate = self.bus.rate();
        let mut state = lock(&self.state);
        let input = state.settings.input2.clone();
        let wanted = match (&input.device_id, rate) {
            (Some(id), Some(rate)) if input.enabled => Some((id.clone(), rate)),
            _ => None,
        };
        let stale = state.input.as_ref().is_some_and(|running| {
            wanted.as_ref().is_none_or(|(id, rate)| {
                &running.device_id != id
                    || running.handle.rate != *rate
                    || running.buffer != input.buffer
            }) || !running.capture.is_running()
        });
        if stale && let Some(running) = state.input.take() {
            self.bus.detach(running.handle.key);
            drop(running);
        }
        if input.enabled && input.device_id.is_none() {
            state.input_error = Some("Choose the input to mix in".to_owned());
        }
        let Some((id, rate)) = wanted else { return };
        if state.input.is_some() {
            return;
        }
        let started = self
            .bus
            .attach_to(INPUT_SOURCE, rate, mix::SECOND_INPUT, input.buffer.ms())
            .and_then(
                |(source, handle)| match AppCapture::start_device(&id, rate, source) {
                    Ok(capture) => Ok(RunningInput {
                        capture,
                        handle,
                        device_id: id.clone(),
                        buffer: input.buffer,
                    }),
                    Err(error) => {
                        self.bus.detach(INPUT_SOURCE);
                        Err(error)
                    }
                },
            );
        match started {
            Ok(running) => {
                state.input = Some(running);
                state.input_error = None;
            }
            Err(error) => state.input_error = Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use micchain_core::chain::EffectConfig;

    fn new_bus() -> &'static Bus {
        Box::leak(Box::new(Bus::new()))
    }

    fn temp_file(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("yap-channels-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder.join("channels.json")
    }

    fn effect(kind: EffectKind) -> ChainConfig {
        ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind,
                ..EffectConfig::default()
            }],
        }
    }

    #[test]
    fn a_missing_or_old_file_gives_the_defaults() {
        let channels = Channels::with_bus(None, new_bus());
        let settings = channels.settings();
        assert_eq!(settings, ChannelSettings::default());
        let list = channels.list();
        let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["soundboard", "apps", "input2"]);
        assert!(list[0].monitored && !list[1].monitored && list[2].monitored);
        assert_eq!(list[2].enabled, Some(false));
        assert_eq!(
            list[2].buffer_ms,
            Some(40),
            "the steady buffer is the default"
        );

        // A file from a later version with unknown fields, a bad level and
        // a group list without the default group still loads safely.
        let path = temp_file("old");
        std::fs::write(
            &path,
            r#"{"version":1,"future":true,"groups":[{"id":"group-1","name":"Music","level":9}],
                "soundboard":{"muted":true,"chain":{"bypassed":false,"effects":[{"kind":"noiseSuppression"}]}}}"#,
        )
        .unwrap();
        let channels = Channels::with_bus(Some(path.clone()), new_bus());
        let settings = channels.settings();
        assert_eq!(settings.groups[0].id, DEFAULT_GROUP);
        assert_eq!(settings.groups[1].name, "Music");
        assert_eq!(settings.groups[1].strip.level, MAX_LEVEL);
        assert!(settings.soundboard.muted);
        assert!(
            settings.soundboard.chain.effects.is_empty(),
            "noise suppression is not for the soundboard"
        );
    }

    #[test]
    fn changes_reach_the_mix_and_the_file() {
        let path = temp_file("set");
        let bus = new_bus();
        let channels = Channels::with_bus(Some(path.clone()), bus);
        channels
            .set(ChannelPatch {
                id: "apps".into(),
                level: Some(0.5),
                muted: Some(true),
                chain: Some(effect(EffectKind::Equalizer)),
                ..ChannelPatch::default()
            })
            .unwrap();
        let apps = bus.channel(mix::APPS).unwrap();
        assert_eq!(apps.gain(), 0.5);
        assert!(apps.muted());
        // The soundboard's level is the soundboard volume.
        channels
            .set(ChannelPatch {
                id: "soundboard".into(),
                level: Some(2.0),
                ..ChannelPatch::default()
            })
            .unwrap();
        assert_eq!(bus.volume(), 2.0);
        assert_eq!(channels.list()[0].level, 2.0);

        for bad in [
            ChannelPatch {
                id: "apps".into(),
                level: Some(5.0),
                ..ChannelPatch::default()
            },
            ChannelPatch {
                id: "apps".into(),
                chain: Some(effect(EffectKind::NoiseSuppression)),
                ..ChannelPatch::default()
            },
            ChannelPatch {
                id: "apps".into(),
                enabled: Some(true),
                ..ChannelPatch::default()
            },
            ChannelPatch {
                id: "nope".into(),
                ..ChannelPatch::default()
            },
        ] {
            assert!(channels.set(bad).is_err());
        }

        // The second input takes noise suppression, a device and a buffer;
        // turning it on adds its channel to the mix, off removes it.
        channels
            .set(ChannelPatch {
                id: "input2".into(),
                enabled: Some(true),
                device_id: Some("{0.0.1.00000000}.{mic-2}".into()),
                device_name: Some("Mic 2".into()),
                buffer: Some(InputBuffer::Quick),
                chain: Some(effect(EffectKind::NoiseSuppression)),
                ..ChannelPatch::default()
            })
            .unwrap();
        assert!(bus.channel(mix::SECOND_INPUT).is_some());
        let input = &channels.list()[2];
        assert_eq!(input.buffer_ms, Some(15));
        assert_eq!(input.device_name.as_deref(), Some("Mic 2"));
        // Audio is stopped: nothing records yet, and that is no error.
        channels.reconcile();
        assert_eq!(channels.list()[2].running, Some(false));
        assert_eq!(channels.list()[2].error, None);

        let reopened = Channels::with_bus(Some(path.clone()), new_bus());
        assert_eq!(reopened.settings(), channels.settings());
        channels
            .set(ChannelPatch {
                id: "input2".into(),
                enabled: Some(false),
                ..ChannelPatch::default()
            })
            .unwrap();
        assert!(bus.channel(mix::SECOND_INPUT).is_none());
    }

    #[test]
    fn each_channel_and_the_mic_have_a_level_in_each_mix() {
        // A file from before the mixes keeps the routing it had: the stream
        // hears everything, the monitor all but app groups.
        let path = temp_file("mixes");
        std::fs::write(
            &path,
            r#"{"version":1,"groups":[{"id":"apps","name":"App audio"},{"id":"group-1","name":"Music"}],
                "input2":{"enabled":true,"deviceId":"mic-2"}}"#,
        )
        .unwrap();
        let bus = new_bus();
        let channels = Channels::with_bus(Some(path.clone()), bus);
        assert_eq!(channels.mic(), MicMix::default());
        assert_eq!(bus.mic_mix(), MixLevels::BOTH);
        let list = channels.list();
        let mixes: Vec<(f32, f32, bool)> = list
            .iter()
            .map(|c| (c.stream, c.monitor, c.monitored))
            .collect();
        assert_eq!(
            mixes,
            [
                (1.0, 1.0, true),
                (1.0, 0.0, false),
                (1.0, 0.0, false),
                (1.0, 1.0, true)
            ]
        );
        let music = group_key(Some("group-1"));
        assert_eq!(bus.channel(music).unwrap().mix(), MixLevels::STREAM);
        assert_eq!(
            bus.channel(mix::SECOND_INPUT).unwrap().mix(),
            MixLevels::BOTH
        );
        assert_eq!(bus.channel(mix::SOUNDBOARD).unwrap().mix(), MixLevels::BOTH);
        // Nothing set yet: nothing new is written for the old routing.
        assert_eq!(channels.settings().groups[1].strip.stream, None);

        // Music in the headphones only, the soundboard heard by the stream
        // only, and the voice out of the monitor.
        channels
            .set(ChannelPatch {
                id: "group-1".into(),
                stream: Some(0.0),
                monitor: Some(0.8),
                ..ChannelPatch::default()
            })
            .unwrap();
        channels
            .set(ChannelPatch {
                id: "soundboard".into(),
                monitor: Some(0.0),
                ..ChannelPatch::default()
            })
            .unwrap();
        channels
            .set(ChannelPatch {
                id: MIC_ID.into(),
                monitor: Some(0.25),
                ..ChannelPatch::default()
            })
            .unwrap();
        let wanted = MixLevels {
            stream: 0.0,
            monitor: 0.8,
        };
        assert_eq!(bus.channel(music).unwrap().mix(), wanted);
        assert_eq!(
            bus.channel(mix::SOUNDBOARD).unwrap().mix(),
            MixLevels {
                stream: 1.0,
                monitor: 0.0
            }
        );
        assert_eq!(
            bus.mic_mix(),
            MixLevels {
                stream: 1.0,
                monitor: 0.25
            }
        );
        let list = channels.list();
        assert!(!list[0].monitored && list[2].monitored);
        assert_eq!((list[2].stream, list[2].monitor), (0.0, 0.8));

        // Out of range, or the mic with anything but its mix levels: refused.
        for bad in [
            ChannelPatch {
                id: "apps".into(),
                stream: Some(1.5),
                ..ChannelPatch::default()
            },
            ChannelPatch {
                id: "apps".into(),
                monitor: Some(f32::NAN),
                ..ChannelPatch::default()
            },
            ChannelPatch {
                id: MIC_ID.into(),
                muted: Some(true),
                ..ChannelPatch::default()
            },
        ] {
            assert!(channels.set(bad).is_err());
        }

        // Saved, and loaded again onto a fresh mix.
        let bus = new_bus();
        let reopened = Channels::with_bus(Some(path.clone()), bus);
        assert_eq!(reopened.settings(), channels.settings());
        assert_eq!(bus.channel(music).unwrap().mix(), wanted);
        assert_eq!(bus.mic_mix().monitor, 0.25);
        assert_eq!(bus.channel(mix::SOUNDBOARD).unwrap().mix().monitor, 0.0);

        // A hand-edited file with levels out of range is made safe.
        std::fs::write(
            &path,
            r#"{"mic":{"stream":7,"monitor":-1},"soundboard":{"stream":-3,"monitor":2}}"#,
        )
        .unwrap();
        let channels = Channels::with_bus(Some(path), new_bus());
        let settings = channels.settings();
        assert_eq!(
            settings.mic,
            MicMix {
                stream: 1.0,
                monitor: 0.0
            }
        );
        assert_eq!(
            settings.soundboard.mix(Kind::Soundboard),
            MixLevels {
                stream: 0.0,
                monitor: 1.0
            }
        );
    }

    fn device(id: &str) -> MixDevice {
        MixDevice {
            device_id: id.to_owned(),
            device_name: Some(id.to_uppercase()),
        }
    }

    #[test]
    fn the_users_mixes_have_levels_and_outputs_and_are_kept() {
        let path = temp_file("user-mixes");
        let bus = new_bus();
        let channels = Channels::with_bus(Some(path.clone()), bus);
        assert!(channels.mixes().is_empty());
        // No mixes: the file has none of their fields, as before.
        channels
            .set(ChannelPatch {
                id: "apps".into(),
                level: Some(0.5),
                ..ChannelPatch::default()
            })
            .unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("mixes"));

        // A new mix has the voice alone.
        let chat = channels.add_mix(" Chat ").unwrap();
        assert_eq!(chat, "mix-1");
        let recording = channels.add_mix("Recording").unwrap();
        let apps = bus.channel(mix::APPS).unwrap();
        assert_eq!((bus.mic_send(0), apps.send(0)), (1.0, 0.0));
        assert_eq!(channels.mixes()[0].name, "Chat");

        // The recording takes the apps at half and the voice at 80 %.
        channels
            .set_mix(MixPatch {
                id: recording.clone(),
                mic: Some(0.8),
                levels: Some(BTreeMap::from([("apps".to_owned(), 0.5)])),
                outputs: Some(vec![device("cable-b"), device("CABLE-B")]),
                ..MixPatch::default()
            })
            .unwrap();
        assert_eq!((bus.mic_send(1), apps.send(1)), (0.8, 0.5));
        assert_eq!(apps.send(0), 0.0, "the chat mix is untouched");
        assert_eq!(channels.mixes()[1].outputs.len(), 1, "a device once");

        // A cable carries one mix.
        let shared = channels
            .set_mix(MixPatch {
                id: chat.clone(),
                outputs: Some(vec![device("cable-a"), device("Cable-B")]),
                ..MixPatch::default()
            })
            .unwrap_err();
        assert!(shared.contains("one mix"), "{shared}");
        for bad in [
            MixPatch {
                id: chat.clone(),
                mic: Some(1.5),
                ..MixPatch::default()
            },
            MixPatch {
                id: chat.clone(),
                levels: Some(BTreeMap::from([("nope".to_owned(), 0.5)])),
                ..MixPatch::default()
            },
            MixPatch {
                id: "mix-9".into(),
                ..MixPatch::default()
            },
            MixPatch {
                id: chat.clone(),
                outputs: Some(vec![device(" ")]),
                ..MixPatch::default()
            },
        ] {
            assert!(channels.set_mix(bad).is_err());
        }
        channels
            .set_mix(MixPatch {
                id: chat.clone(),
                outputs: Some(vec![device("cable-a")]),
                muted: Some(true),
                ..MixPatch::default()
            })
            .unwrap();

        // The audio controller is asked for each output, in its mix's slot.
        let wanted = channels.try_wanted_outputs().unwrap();
        assert_eq!(wanted.len(), 2);
        assert_eq!((wanted[0].slot, wanted[0].muted), (0, true));
        assert_eq!(
            (wanted[1].slot, wanted[1].device_id.as_str()),
            (1, "cable-b")
        );
        assert_ne!(wanted[0].key, wanted[1].key);
        assert_eq!(
            channels.try_wanted_outputs().unwrap(),
            wanted,
            "stable keys"
        );

        // What it found shows only while audio runs.
        let report = OutputReport {
            mix_id: recording.clone(),
            device_id: "CABLE-B".into(),
            running: true,
            latency_ms: Some(12.0),
            recording_id: Some("cable-b-recording".into()),
            ..OutputReport::default()
        };
        assert!(channels.try_report_outputs(&[report]));
        assert!(!channels.mixes()[1].outputs[0].running);
        let seat = micchain_core::mix::Seat::on(bus, 48_000);
        let output = &channels.mixes()[1].outputs[0];
        assert!(output.running && output.latency_ms == Some(12.0));
        assert_eq!(output.device_name.as_deref(), Some("CABLE-B"));
        assert_eq!(output.recording_id.as_deref(), Some("cable-b-recording"));
        drop(seat);

        // A group the recording hears takes its level when it joins, and
        // loses it when it goes.
        let music = channels.add_group("Music", None).unwrap();
        channels
            .set_mix(MixPatch {
                id: recording.clone(),
                levels: Some(BTreeMap::from([(music.clone(), 1.0)])),
                ..MixPatch::default()
            })
            .unwrap();
        assert_eq!(bus.channel(group_key(Some(&music))).unwrap().send(1), 1.0);
        channels.remove_group(&music).unwrap();
        assert!(!channels.mixes()[1].levels.contains_key(&music));

        // Saved, and loaded again onto a fresh bus with the same levels.
        let fresh = new_bus();
        let reopened = Channels::with_bus(Some(path.clone()), fresh);
        assert_eq!(reopened.settings(), channels.settings());
        assert_eq!(fresh.mic_send(1), 0.8);
        assert_eq!(fresh.channel(mix::APPS).unwrap().send(1), 0.5);

        // Removing a mix frees its slot; the next mix starts from nothing.
        channels.remove_mix(&chat).unwrap();
        assert!(channels.remove_mix(&chat).is_err());
        assert_eq!(bus.mic_send(0), 0.0, "a free slot hears nothing");
        let third = channels.add_mix("Stream two").unwrap();
        assert_eq!(third, "mix-1");
        assert_eq!((bus.mic_send(0), apps.send(0)), (1.0, 0.0));
        channels.add_mix("Three").unwrap();
        channels.add_mix("Four").unwrap();
        assert!(channels.add_mix("Five").is_err());
        assert!(channels.add_mix("  ").is_err());
    }

    #[test]
    fn a_hand_edited_file_of_mixes_is_made_safe() {
        let path = temp_file("bad-mixes");
        std::fs::write(
            &path,
            r#"{"mixes":[
                {"id":"a","name":"","mic":3,"levels":{"apps":-1},"outputs":[{"deviceId":"c1"},{"deviceId":""}]},
                {"id":"a","name":"Duplicate"},
                {"id":"b","outputs":[{"deviceId":"C1"},{"deviceId":"c2"}]},
                {"id":"c"},{"id":"d"},{"id":"e"}]}"#,
        )
        .unwrap();
        let channels = Channels::with_bus(Some(path), new_bus());
        let mixes = channels.settings().mixes;
        let ids: Vec<&str> = mixes.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d"]);
        assert_eq!((mixes[0].name.as_str(), mixes[0].mic), ("Mix", 1.0));
        assert_eq!(mixes[0].levels["apps"], 0.0);
        assert_eq!(
            mixes[0].outputs,
            [MixDevice {
                device_id: "c1".into(),
                device_name: None
            }]
        );
        // The device the first mix plays on is not the second's too.
        assert_eq!(mixes[1].outputs.len(), 1);
        assert_eq!(mixes[1].outputs[0].device_id, "c2");
    }

    #[test]
    fn groups_come_and_go() {
        let bus = new_bus();
        let channels = Channels::with_bus(None, bus);
        let id = channels.add_group("  Music  ", None).unwrap();
        assert_eq!(id, "group-1");
        assert!(channels.has_group(&id));
        assert!(bus.channel(group_key(Some(&id))).is_some());
        assert_eq!(channels.list()[2].name, "Music");
        assert!(channels.add_group("   ", None).is_err());
        channels
            .set(ChannelPatch {
                id: id.clone(),
                name: Some("Game".into()),
                ..ChannelPatch::default()
            })
            .unwrap();
        assert_eq!(channels.list()[2].name, "Game");
        for n in 2..MAX_GROUPS {
            channels.add_group(&format!("Extra {n}"), None).unwrap();
        }
        assert!(channels.add_group("One too many", None).is_err());
        assert!(channels.remove_group(DEFAULT_GROUP).is_err());
        channels.remove_group(&id).unwrap();
        assert!(!channels.has_group(&id));
        assert!(bus.channel(group_key(Some(&id))).is_none());
        assert!(channels.remove_group(&id).is_err());
        assert_eq!(group_key(None), mix::APPS);
        assert_eq!(group_key(Some(DEFAULT_GROUP)), mix::APPS);
        assert_ne!(group_key(Some("group-1")), group_key(Some("group-2")));
    }

    /// An app of the default group that plays on `device`.
    fn plays_on(device: &str) -> Option<(Vec<Place>, Heard)> {
        let place = Place {
            exe: "music.exe".into(),
            channel: DEFAULT_GROUP.into(),
            devices: vec![device.into()],
            ..Place::default()
        };
        let heard = Heard {
            you: vec!["phones".into()],
            others: vec!["cable".into()],
        };
        Some((vec![place], heard))
    }

    fn levels(stream: f32, monitor: f32) -> MixLevels {
        MixLevels { stream, monitor }
    }

    #[test]
    fn what_is_heard_already_is_held_back_and_its_level_stays() {
        let path = temp_file("held");
        let bus = new_bus();
        let channels = Channels::with_bus(Some(path.clone()), bus);
        let raise = |monitor: f32| {
            channels.set(ChannelPatch {
                id: DEFAULT_GROUP.into(),
                monitor: Some(monitor),
                ..ChannelPatch::default()
            })
        };
        raise(0.8).unwrap();
        let mix = || bus.channel(mix::APPS).unwrap().mix();
        assert_eq!(mix(), levels(1.0, 0.8));

        // It plays in the headphones: yap adds no copy there.
        channels.set_places(plays_on("phones"));
        assert_eq!(mix(), levels(1.0, 0.0));
        let info = channels.list().remove(1);
        assert_eq!(info.held.monitor, Some(once::Reason::Direct));
        assert_eq!((info.monitor, info.monitored), (0.8, false));
        // Moving the slider, or anything else, does not let it through.
        raise(0.6).unwrap();
        channels.add_group("Other", None).unwrap();
        assert_eq!(mix(), levels(1.0, 0.0));
        // Not finding out changes nothing either.
        channels.set_places(None);
        assert_eq!(mix(), levels(1.0, 0.0));
        // The file has what the user set.
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("0.6") && !saved.contains("held"));

        // It moves away: heard through yap at the level it was set to.
        channels.set_places(plays_on("speakers"));
        assert_eq!(mix(), levels(1.0, 0.6));
        assert!(channels.list()[1].held.is_empty());
        // Into yap's own mic: others have it there.
        channels.set_places(plays_on("cable"));
        assert_eq!(mix(), levels(0.0, 0.6));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_mix_moved_to_where_an_app_plays_drops_it_at_once() {
        let bus = new_bus();
        let channels = Channels::with_bus(None, bus);
        let id = channels.add_mix("Recording").unwrap();
        let play_on = |device: &str| {
            channels.set_mix(MixPatch {
                id: id.clone(),
                levels: Some([(DEFAULT_GROUP.to_owned(), 0.5)].into()),
                outputs: Some(vec![MixDevice {
                    device_id: device.into(),
                    device_name: None,
                }]),
                ..MixPatch::default()
            })
        };
        let sent = || bus.channel(mix::APPS).unwrap().send(0);
        channels.set_places(plays_on("speakers"));
        play_on("other").unwrap();
        assert_eq!(sent(), 0.5);
        play_on("speakers").unwrap();
        assert_eq!(sent(), 0.0);
        play_on("other").unwrap();
        assert_eq!(sent(), 0.5);
    }

    #[test]
    fn a_newly_shared_app_waits_until_it_is_known_where_it_plays() {
        let bus = new_bus();
        let channels = Channels::with_bus(None, bus);
        channels.set_places(plays_on("speakers"));
        let mix = || bus.channel(mix::APPS).unwrap().mix();
        channels.hold_unseen(DEFAULT_GROUP);
        channels
            .set(ChannelPatch {
                id: DEFAULT_GROUP.into(),
                monitor: Some(1.0),
                ..ChannelPatch::default()
            })
            .unwrap();
        assert_eq!(mix(), levels(1.0, 0.0), "others hear it from the start");
        // The same answer as before still ends the wait, and so does none.
        channels.set_places(plays_on("speakers"));
        assert_eq!(mix(), levels(1.0, 1.0));
        channels.hold_unseen(DEFAULT_GROUP);
        channels.set_places(None);
        assert_eq!(mix(), levels(1.0, 1.0));
    }
}
