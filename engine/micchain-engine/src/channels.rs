//! Channels: the strips of yap's mixer besides the microphone. The
//! soundboard, groups of apps and a second input each have a level, a mute,
//! a meter and, optionally, a chain of built-in effects of their own. The
//! audio side is `micchain_core::mix`; this side keeps the settings (in
//! `channels.json`, beside the settings file), hands them to the mix and runs
//! the second input's recording. See `docs/adr/0001-mixer-channels.md`.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use micchain_core::apps::AppCapture;
use micchain_core::chain::{ChainConfig, EffectKind};
use micchain_core::mix::{self, Bus, SourceHandle};
use serde::{Deserialize, Serialize};

/// App groups at most, the default one included. With the soundboard and the
/// second input that keeps within the mix's channel limit.
pub const MAX_GROUPS: usize = 5;
/// The highest level, as a linear gain (+12 dB); the app shows 0 to 200 %.
pub const MAX_LEVEL: f32 = 4.0;
/// The ID of the group apps are in unless they are put in another.
pub const DEFAULT_GROUP: &str = "apps";
const SOUNDBOARD_ID: &str = "soundboard";
const INPUT_ID: &str = "input2";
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
}

impl Default for Strip {
    fn default() -> Self {
        Self {
            level: 1.0,
            muted: false,
            chain: ChainConfig::default(),
        }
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SecondInput {
    pub enabled: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub buffer: InputBuffer,
    #[serde(flatten)]
    pub strip: Strip,
}

impl Default for SecondInput {
    fn default() -> Self {
        Self {
            enabled: false,
            device_id: None,
            device_name: None,
            buffer: InputBuffer::default(),
            strip: Strip::default(),
        }
    }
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
}

impl Default for ChannelSettings {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            soundboard: Strip::default(),
            groups: vec![AppGroup::default()],
            input2: SecondInput::default(),
        }
    }
}

impl ChannelSettings {
    /// Makes a loaded file safe to use: the default group first, levels in
    /// range, at most [`MAX_GROUPS`] groups and only chains a channel may run.
    fn sanitize(&mut self) {
        self.version = FILE_VERSION;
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
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Soundboard,
    Apps,
    Input,
}

impl Strip {
    fn sanitize(&mut self, kind: Kind) {
        if !self.level.is_finite() {
            self.level = 1.0;
        }
        self.level = self.level.clamp(0.0, MAX_LEVEL);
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
    /// The monitor hears it as well as the main output.
    pub monitored: bool,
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

/// A change to one channel; absent fields are left alone.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ChannelPatch {
    pub id: String,
    pub name: Option<String>,
    pub level: Option<f32>,
    pub muted: Option<bool>,
    pub chain: Option<ChainConfig>,
    /// The second input only.
    pub enabled: Option<bool>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub buffer: Option<InputBuffer>,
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
}

pub struct Channels {
    state: Mutex<State>,
    path: Option<PathBuf>,
    bus: &'static Bus,
}

impl Channels {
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
        let channels = Self {
            state: Mutex::new(State {
                settings,
                input: None,
                input_error: None,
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
        // The soundboard's level is its volume, set by the app.
        if let Some(handle) = self.bus.channel(mix::SOUNDBOARD) {
            handle.set_muted(settings.soundboard.muted);
        }
        let _ = self
            .bus
            .set_channel_chain(mix::SOUNDBOARD, &settings.soundboard.chain);
        for group in &settings.groups {
            self.apply_strip(group_key(Some(&group.id)), false, &group.strip);
        }
        if settings.input2.enabled {
            self.apply_strip(mix::SECOND_INPUT, true, &settings.input2.strip);
        }
    }

    fn apply_strip(&self, key: u64, monitored: bool, strip: &Strip) {
        let Ok(handle) = self.bus.add_channel(key, monitored) else {
            return;
        };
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

    /// Whether `id` names an app group.
    pub fn has_group(&self, id: &str) -> bool {
        lock(&self.state)
            .settings
            .groups
            .iter()
            .any(|group| group.id == id)
    }

    /// The channels, each with its meter since the last look.
    pub fn list(&self) -> Vec<ChannelInfo> {
        let state = lock(&self.state);
        let settings = &state.settings;
        let peak = |key: u64| self.bus.channel(key).map_or(0.0, |h| h.take_peak());
        let mut list = Vec::with_capacity(settings.groups.len() + 2);
        let plain = |id: &str, kind, name: &str, strip: &Strip, monitored, peak| ChannelInfo {
            id: id.to_owned(),
            kind,
            name: name.to_owned(),
            level: strip.level,
            muted: strip.muted,
            chain: strip.chain.clone(),
            monitored,
            peak,
            enabled: None,
            device_id: None,
            device_name: None,
            buffer: None,
            buffer_ms: None,
            running: None,
            error: None,
        };
        let mut soundboard = plain(
            SOUNDBOARD_ID,
            Kind::Soundboard,
            "Soundboard",
            &settings.soundboard,
            true,
            peak(mix::SOUNDBOARD),
        );
        soundboard.level = self.bus.volume();
        list.push(soundboard);
        for group in &settings.groups {
            list.push(plain(
                &group.id,
                Kind::Apps,
                &group.name,
                &group.strip,
                false,
                peak(group_key(Some(&group.id))),
            ));
        }
        let input = &settings.input2;
        let mut second = plain(
            INPUT_ID,
            Kind::Input,
            "Second input",
            &input.strip,
            true,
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
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let settings = &mut state.settings;
        let (key, kind, monitored) = match patch.id.as_str() {
            SOUNDBOARD_ID => (mix::SOUNDBOARD, Kind::Soundboard, true),
            INPUT_ID => (mix::SECOND_INPUT, Kind::Input, true),
            id if settings.groups.iter().any(|g| g.id == id) => {
                (group_key(Some(id)), Kind::Apps, false)
            }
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
                }
                self.bus.set_channel_chain(key, &strip.chain)?;
            }
            Kind::Input if !input_on => {
                self.stop_input();
                self.bus.remove_channel(key);
            }
            _ => {
                let handle = self.bus.add_channel(key, monitored)?;
                handle.set_gain(strip.level);
                handle.set_muted(strip.muted);
                self.bus.set_channel_chain(key, &strip.chain)?;
            }
        }
        Ok(())
    }

    /// Adds an app group named `name`; returns its ID.
    pub fn add_group(&self, name: &str) -> Result<String, String> {
        let name: String = name.trim().chars().take(40).collect();
        if name.is_empty() {
            return Err("name the group".to_owned());
        }
        let mut state = lock(&self.state);
        if state.settings.groups.len() >= MAX_GROUPS {
            return Err(format!("yap has room for {MAX_GROUPS} app groups"));
        }
        let id = (1..)
            .map(|n| format!("group-{n}"))
            .find(|id| !state.settings.groups.iter().any(|g| &g.id == id))
            .expect("a free ID");
        let group = AppGroup {
            id: id.clone(),
            name,
            strip: Strip::default(),
        };
        state.settings.groups.push(group.clone());
        let settings = state.settings.clone();
        drop(state);
        if let Err(error) = self.bus.add_channel(group_key(Some(&id)), false) {
            lock(&self.state).settings.groups.retain(|g| g.id != id);
            return Err(error);
        }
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
        let settings = state.settings.clone();
        drop(state);
        self.bus.remove_channel(group_key(Some(id)));
        self.save(&settings);
        Ok(())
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
    fn groups_come_and_go() {
        let bus = new_bus();
        let channels = Channels::with_bus(None, bus);
        let id = channels.add_group("  Music  ").unwrap();
        assert_eq!(id, "group-1");
        assert!(channels.has_group(&id));
        assert!(bus.channel(group_key(Some(&id))).is_some());
        assert_eq!(channels.list()[2].name, "Music");
        assert!(channels.add_group("   ").is_err());
        channels
            .set(ChannelPatch {
                id: id.clone(),
                name: Some("Game".into()),
                ..ChannelPatch::default()
            })
            .unwrap();
        assert_eq!(channels.list()[2].name, "Game");
        for n in 0..3 {
            channels.add_group(&format!("Extra {n}")).unwrap();
        }
        assert!(channels.add_group("One too many").is_err());
        assert!(channels.remove_group(DEFAULT_GROUP).is_err());
        channels.remove_group(&id).unwrap();
        assert!(!channels.has_group(&id));
        assert!(bus.channel(group_key(Some(&id))).is_none());
        assert!(channels.remove_group(&id).is_err());
        assert_eq!(group_key(None), mix::APPS);
        assert_eq!(group_key(Some(DEFAULT_GROUP)), mix::APPS);
        assert_ne!(group_key(Some("group-1")), group_key(Some("group-2")));
    }
}
