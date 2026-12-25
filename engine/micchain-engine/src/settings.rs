//! Engine settings, persisted as JSON so the microphone path comes back the
//! way it was left.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use micchain_core::asio::BufferChoice;
use micchain_core::chain::{ChainConfig, MonitorTap};
use micchain_core::dsp::InputChannels;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub const GAIN_DB_MIN: f32 = -60.0;
pub const GAIN_DB_MAX: f32 = 24.0;
pub const MARGIN_MS_MAX: f32 = 50.0;

/// Whether yap chooses the engine options or the user does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnginePreset {
    /// The options below are ignored in favour of [`EngineOptions::AUTO`].
    Auto,
    Custom,
}

/// How the delay to a virtual cable is worked out. A cable's own playback
/// clock can be off by tens of milliseconds, depending on which side opened
/// first, so it is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CableDelay {
    /// Counts the cable as one of its periods.
    #[default]
    Estimate,
    /// Records the cable's recording side and finds yap's output in it. Only
    /// updates while there is sound.
    Measure,
}

/// Which of the input device's channels the microphone path takes. Applied
/// before the effects, so the processed microphone, the virtual cable and the
/// monitor all hear the result.
///
/// The default is `Mono`: a microphone is one channel, and on an interface
/// with two inputs it arrives on one side only ("my mic is only in my left
/// ear"). On a device with one channel every mode sounds the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputChannelMode {
    /// One input on both sides: the one `captureChannel` names, or the first.
    #[default]
    Mono,
    /// The first two inputs averaged, on both sides.
    Mix,
    /// The first two inputs as they are, left and right.
    Stereo,
}

/// The options the audio path actually runs with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineOptions {
    pub low_latency: bool,
    pub exclusive_capture: bool,
    pub exclusive_render: bool,
    pub asio: bool,
    /// Use ASIO even when its buffer adds delay compared with Windows.
    pub asio_long_buffer: bool,
    pub margin_ms: f32,
    pub cable_delay: CableDelay,
}

impl EngineOptions {
    /// What the Auto preset runs. Every part already adapts to the devices:
    /// periods a driver doesn't keep are not used, and ASIO is only taken when
    /// it is faster. Exclusive mode stays off because it locks other apps out.
    pub const AUTO: Self = Self {
        low_latency: true,
        exclusive_capture: false,
        exclusive_render: false,
        asio: true,
        asio_long_buffer: false,
        margin_ms: 1.0,
        cable_delay: CableDelay::Estimate,
    };
}

/// Bumped when the file layout changes in a way older engines cannot read.
const SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioSettings {
    pub chain: ChainConfig,
    /// Whether the microphone path should be running.
    pub enabled: bool,
    /// Endpoint ID, or `null` to follow the default recording device.
    pub capture_device_id: Option<String>,
    /// Endpoint ID, or `null` to follow the default playback device.
    pub render_device_id: Option<String>,
    /// The friendly name the input had when last seen, so it can be found
    /// again if Windows gives it a new endpoint ID. Absent in older files;
    /// filled in the first time the saved ID is seen.
    pub capture_device_name: Option<String>,
    pub render_device_name: Option<String>,
    pub monitor_device_name: Option<String>,
    /// The 0-based input that `input_channels: mono` takes, or `null` for the
    /// first. The other modes leave it alone.
    pub capture_channel: Option<u16>,
    /// Absent in older files, which then get the default: mono.
    pub input_channels: InputChannelMode,
    pub gain_db: f32,
    pub muted: bool,
    /// Ask each driver for its smallest shared-mode buffer.
    pub low_latency: bool,
    /// Take the input device for yap alone, for a lower delay. Other apps
    /// cannot use it while audio runs.
    pub exclusive_capture: bool,
    /// The same for the main output, which then plays nothing but yap.
    pub exclusive_render: bool,
    /// Take the input through its device's ASIO driver when it has one, for
    /// the lowest delay the interface offers. Other apps keep the device.
    pub asio: bool,
    /// A registered ASIO driver to record through instead, by name, such as
    /// ASIO4ALL or FlexASIO for a device without a driver of its own. `None`
    /// uses the input device's own driver when it has one.
    pub asio_driver: Option<String>,
    /// Use ASIO even when its buffer is no shorter than Windows' period. That
    /// adds delay; some prefer it for the driver's own timing. A choice
    /// between delay and stability, so it is the user's to make.
    pub asio_long_buffer: bool,
    /// Which of the ASIO driver's buffer sizes the input asks for: the
    /// smallest, the one its control panel is set to, or the largest. Less
    /// delay against fewer clicks, so it is the user's choice. Absent in
    /// older files, which get `balanced`: the size yap always used.
    pub asio_buffer: BufferChoice,
    pub monitor_enabled: bool,
    pub monitor_device_id: Option<String>,
    /// Where the monitor hears the chain from: the whole chain (the default,
    /// and what files from before it get), before the first effect that adds
    /// delay, or the microphone alone. Less delay in the headphones for fewer
    /// effects heard there; the stream always gets the whole chain.
    pub monitor_tap: MonitorTap,
    /// Play the monitor through the input's own ASIO driver when the
    /// headphones are on the same interface: a few milliseconds in place of
    /// Windows' twenty and more. The headphones' own effects don't apply.
    pub monitor_direct: bool,
    /// `None` in files from before presets: the options then decide. Absent
    /// in a file means `None`, not the default of a fresh install.
    #[serde(default)]
    pub engine_preset: Option<EnginePreset>,
    /// Audio kept beyond the worst moment the devices have shown, in ms.
    pub margin_ms: f32,
    pub cable_delay: CableDelay,
    /// The headphone path: what the user hears, through its own chain.
    pub headphones: HeadphoneSettings,
    /// Put the Windows level of the input back whenever another app (a chat
    /// app's automatic gain, a game) changes it, while the microphone path is
    /// on. Off by default and in files from before it existed.
    pub gain_lock: bool,
    /// The level the lock holds and the input it was taken on. Set by the
    /// engine from the input's level when the lock starts without one; cleared
    /// when the lock is turned on or off, so turning it on holds the level the
    /// input has at that moment.
    pub gain_lock_level: Option<HeldLevel>,
}

/// A Windows input level the gain lock holds: Windows' own 0 to 1 slider
/// value on endpoint `device_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldLevel {
    pub device_id: String,
    pub level: f32,
}

impl HeldLevel {
    /// The level to hold on `device_id`: this one when it was taken there.
    /// Another input's level is never pushed onto a different microphone.
    pub fn for_device(held: Option<&Self>, device_id: &str) -> Option<f32> {
        held.filter(|held| held.device_id == device_id)
            .map(|held| held.level)
    }
}

/// A second, independent path for listening: yap captures what Windows plays
/// to `source` (a device apps play to, usually a virtual cable set as the
/// Windows default output), runs it through its own chain and plays it on
/// `output`, the user's headphones. It runs whether or not the microphone
/// path does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HeadphoneSettings {
    pub enabled: bool,
    /// Playback endpoint captured by loopback. Never a default: following the
    /// default output would capture the headphones themselves.
    pub source_device_id: Option<String>,
    pub source_device_name: Option<String>,
    /// Playback endpoint the processed sound goes to.
    pub output_device_id: Option<String>,
    pub output_device_name: Option<String>,
    /// Output volume after the chain.
    pub gain_db: f32,
    /// Built-in effects only; plugins stay on the microphone chain.
    pub chain: ChainConfig,
    /// Make the source the Windows default output while the path runs, so
    /// everything apps play goes through it. Off in files from before it
    /// existed: those users routed Windows themselves.
    pub route_windows_output: bool,
    /// Where Windows played before yap moved its output to the source; set
    /// while it is moved, and saved so a crash can still put it back.
    pub windows_output_moved: Option<MovedWindowsOutput>,
}

/// Windows' default playback devices before yap made `source` the default.
/// A role that is `None` was not moved (or had no default).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovedWindowsOutput {
    pub source: String,
    pub everything: Option<String>,
    pub communications: Option<String>,
}

impl Default for HeadphoneSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            source_device_id: None,
            source_device_name: None,
            output_device_id: None,
            output_device_name: None,
            gain_db: 0.0,
            chain: ChainConfig::default(),
            route_windows_output: false,
            windows_output_moved: None,
        }
    }
}

/// A partial update of [`HeadphoneSettings`]; absent fields are left alone.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct HeadphoneSettingsPatch {
    pub enabled: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub source_device_id: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    pub output_device_id: Option<Option<String>>,
    pub gain_db: Option<f32>,
    pub route_windows_output: Option<bool>,
}

impl HeadphoneSettings {
    /// Applies `patch`. `Levels` means a running path takes it live;
    /// `Streams` means it must be reopened.
    pub fn apply(&mut self, patch: HeadphoneSettingsPatch) -> Result<PatchEffect, String> {
        if let Some(gain_db) = patch.gain_db
            && !(GAIN_DB_MIN..=GAIN_DB_MAX).contains(&gain_db)
        {
            return Err(format!(
                "gainDb must be between {GAIN_DB_MIN} and {GAIN_DB_MAX}"
            ));
        }
        let before = self.clone();
        if let Some(enabled) = patch.enabled {
            self.enabled = enabled;
        }
        if let Some(id) = patch.source_device_id {
            self.source_device_id = id.filter(|id| !id.is_empty());
            if self.source_device_id != before.source_device_id {
                self.source_device_name = None;
            }
        }
        if let Some(id) = patch.output_device_id {
            self.output_device_id = id.filter(|id| !id.is_empty());
            if self.output_device_id != before.output_device_id {
                self.output_device_name = None;
            }
        }
        if let Some(gain_db) = patch.gain_db {
            self.gain_db = gain_db;
        }
        if let Some(route) = patch.route_windows_output {
            self.route_windows_output = route;
        }
        Ok(
            if self.enabled != before.enabled
                || self.source_device_id != before.source_device_id
                || self.output_device_id != before.output_device_id
            {
                PatchEffect::Streams
            } else if *self != before {
                PatchEffect::Levels
            } else {
                PatchEffect::Nothing
            },
        )
    }

    /// Checks a chain for the headphones: valid, and built-in effects only.
    /// Noise suppression is for a voice; on music or a game it would take
    /// most of the sound away.
    pub fn check_chain(chain: &ChainConfig) -> Result<(), String> {
        use micchain_core::chain::EffectKind;
        chain.validate()?;
        for effect in &chain.effects {
            match effect.kind {
                EffectKind::Plugin => {
                    return Err("plugins can only be used on the microphone chain".to_owned());
                }
                EffectKind::NoiseSuppression => {
                    return Err(
                        "noise suppression can only be used on the microphone chain".to_owned()
                    );
                }
                EffectKind::Tune => {
                    return Err("Tune is for one voice, not for what you hear".to_owned());
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Why the path cannot run with these devices, or `None` when it can.
    pub fn device_problem(&self, microphone_output: Option<&str>) -> Option<String> {
        let (Some(source), Some(output)) = (&self.source_device_id, &self.output_device_id) else {
            return Some("Choose what to listen to and your headphones".to_owned());
        };
        if source == output {
            return Some(
                "The source and the headphones must be different devices, or the sound would loop"
                    .to_owned(),
            );
        }
        if microphone_output == Some(source.as_str()) {
            return Some(
                "The source is the device yap plays your microphone to; choose another".to_owned(),
            );
        }
        None
    }

    fn sanitize(&mut self) {
        if Self::check_chain(&self.chain).is_err() {
            self.chain = ChainConfig::default();
        }
        if !self.gain_db.is_finite() {
            self.gain_db = 0.0;
        }
        self.gain_db = self.gain_db.clamp(GAIN_DB_MIN, GAIN_DB_MAX);
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            chain: ChainConfig::default(),
            enabled: false,
            capture_device_id: None,
            render_device_id: None,
            capture_device_name: None,
            render_device_name: None,
            monitor_device_name: None,
            capture_channel: None,
            input_channels: InputChannelMode::Mono,
            gain_db: 0.0,
            muted: true,
            low_latency: true,
            exclusive_capture: false,
            exclusive_render: false,
            asio: true,
            asio_driver: None,
            asio_long_buffer: false,
            asio_buffer: BufferChoice::Balanced,
            monitor_enabled: false,
            monitor_device_id: None,
            monitor_tap: MonitorTap::FullChain,
            monitor_direct: false,
            engine_preset: Some(EnginePreset::Auto),
            margin_ms: EngineOptions::AUTO.margin_ms,
            cable_delay: CableDelay::Estimate,
            headphones: HeadphoneSettings::default(),
            gain_lock: false,
            gain_lock_level: None,
        }
    }
}

/// A partial update. An absent field is left alone; for the nullable settings,
/// an explicit `null` means "back to the default".
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AudioSettingsPatch {
    #[serde(deserialize_with = "present")]
    pub capture_device_id: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    pub render_device_id: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    pub capture_channel: Option<Option<u16>>,
    pub input_channels: Option<InputChannelMode>,
    pub gain_db: Option<f32>,
    pub muted: Option<bool>,
    pub low_latency: Option<bool>,
    pub exclusive_capture: Option<bool>,
    pub exclusive_render: Option<bool>,
    pub asio: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub asio_driver: Option<Option<String>>,
    pub asio_long_buffer: Option<bool>,
    pub asio_buffer: Option<BufferChoice>,
    pub monitor_enabled: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub monitor_device_id: Option<Option<String>>,
    pub monitor_tap: Option<MonitorTap>,
    pub monitor_direct: Option<bool>,
    pub engine_preset: Option<EnginePreset>,
    pub margin_ms: Option<f32>,
    pub cable_delay: Option<CableDelay>,
    pub gain_lock: Option<bool>,
}

/// Distinguishes a field that is present (even as `null`) from an absent one.
fn present<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// What a patch changed, so the caller knows how much work applying it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchEffect {
    Nothing,
    /// Only level or input channel settings changed; a running stream can
    /// take them live.
    Levels,
    Monitoring,
    /// A device or stream setting changed; a running stream must be reopened.
    Streams,
}

impl AudioSettings {
    /// Applies `patch`, rejecting values that make no sense.
    pub fn apply(&mut self, patch: AudioSettingsPatch) -> Result<PatchEffect, String> {
        if let Some(gain_db) = patch.gain_db
            && !(GAIN_DB_MIN..=GAIN_DB_MAX).contains(&gain_db)
        {
            return Err(format!(
                "gainDb must be between {GAIN_DB_MIN} and {GAIN_DB_MAX}"
            ));
        }
        if let Some(margin) = patch.margin_ms
            && !(0.0..=MARGIN_MS_MAX).contains(&margin)
        {
            return Err(format!("marginMs must be between 0 and {MARGIN_MS_MAX}"));
        }

        let before = self.clone();
        let options_before = self.engine();
        // Changing an option without naming a preset (an older app, a script)
        // means Custom from what Auto runs, rather than a change that does
        // nothing. Sending back the stored options, as the mute button does,
        // changes nothing.
        let stored = self.custom_options();
        let changes = patch.low_latency.is_some_and(|v| v != stored.low_latency)
            || patch
                .exclusive_capture
                .is_some_and(|v| v != stored.exclusive_capture)
            || patch
                .exclusive_render
                .is_some_and(|v| v != stored.exclusive_render)
            || patch.asio.is_some_and(|v| v != stored.asio)
            || patch
                .asio_long_buffer
                .is_some_and(|v| v != stored.asio_long_buffer)
            || patch.margin_ms.is_some_and(|v| v != stored.margin_ms)
            || patch.cable_delay.is_some_and(|v| v != stored.cable_delay);
        if patch.engine_preset.is_none() && self.preset() == EnginePreset::Auto && changes {
            self.set_custom_options(EngineOptions::AUTO);
            self.engine_preset = Some(EnginePreset::Custom);
        }
        if let Some(id) = patch.capture_device_id {
            self.capture_device_id = id.filter(|id| !id.is_empty());
        }
        if let Some(id) = patch.render_device_id {
            self.render_device_id = id.filter(|id| !id.is_empty());
        }
        // A name belongs to the ID it was seen with; the engine fills in the
        // new one when it sees the device.
        if self.capture_device_id != before.capture_device_id {
            self.capture_device_name = None;
        }
        if self.render_device_id != before.render_device_id {
            self.render_device_name = None;
        }
        if let Some(channel) = patch.capture_channel {
            self.capture_channel = channel;
        }
        // A client that knows only `captureChannel` (an older app, a script)
        // meant "this channel alone" by a number and "every channel" by null.
        // Sending back the stored channel, as the mute button does, changes
        // nothing.
        if let Some(mode) = patch.input_channels {
            self.input_channels = mode;
        } else if self.capture_channel != before.capture_channel {
            self.input_channels = match self.capture_channel {
                Some(_) => InputChannelMode::Mono,
                None => InputChannelMode::Stereo,
            };
        }
        if let Some(low_latency) = patch.low_latency {
            self.low_latency = low_latency;
        }
        if let Some(exclusive) = patch.exclusive_capture {
            self.exclusive_capture = exclusive;
        }
        if let Some(exclusive) = patch.exclusive_render {
            self.exclusive_render = exclusive;
        }
        if let Some(asio) = patch.asio {
            self.asio = asio;
        }
        if let Some(driver) = patch.asio_driver {
            self.asio_driver = driver
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty());
        }
        if let Some(long_buffer) = patch.asio_long_buffer {
            self.asio_long_buffer = long_buffer;
        }
        if let Some(buffer) = patch.asio_buffer {
            self.asio_buffer = buffer;
        }
        if let Some(enabled) = patch.monitor_enabled {
            self.monitor_enabled = enabled;
        }
        if let Some(device) = patch.monitor_device_id {
            self.monitor_device_id = device.filter(|v| !v.is_empty());
            if self.monitor_device_id != before.monitor_device_id {
                self.monitor_device_name = None;
            }
        }
        // Taken live, like a level: the streams stay as they are.
        if let Some(tap) = patch.monitor_tap {
            self.monitor_tap = tap;
        }
        if let Some(direct) = patch.monitor_direct {
            self.monitor_direct = direct;
        }
        if let Some(gain_db) = patch.gain_db {
            self.gain_db = gain_db;
        }
        if let Some(muted) = patch.muted {
            self.muted = muted;
        }
        if let Some(preset) = patch.engine_preset {
            self.engine_preset = Some(preset);
        }
        if let Some(margin) = patch.margin_ms {
            self.margin_ms = margin;
        }
        if let Some(cable_delay) = patch.cable_delay {
            self.cable_delay = cable_delay;
        }
        if let Some(lock) = patch.gain_lock
            && lock != self.gain_lock
        {
            // Turning the lock on holds the level the input has now, not one
            // from the last time it was on.
            self.gain_lock = lock;
            self.gain_lock_level = None;
        }

        Ok(
            if self.capture_device_id != before.capture_device_id
                || self.render_device_id != before.render_device_id
                || self.asio_driver != before.asio_driver
                // A new size is only ever given to a stopped driver: the
                // path is stopped and opened again.
                || self.asio_buffer != before.asio_buffer
                || self.engine() != options_before
                // Only Auto may prefer exclusive mode for a selected cable.
                // Custom must honour the explicit choice even with identical options.
                || (self.render_device_id.is_some() && self.preset() != before.preset())
            {
                PatchEffect::Streams
            } else if self.monitor_enabled != before.monitor_enabled
                || self.monitor_device_id != before.monitor_device_id
                || self.monitor_direct != before.monitor_direct
            {
                PatchEffect::Monitoring
            } else if *self != before {
                PatchEffect::Levels
            } else {
                PatchEffect::Nothing
            },
        )
    }

    /// The preset in force. Settings from before presets are Auto when their
    /// options are what Auto runs, so nobody's choices are overridden.
    pub fn preset(&self) -> EnginePreset {
        self.engine_preset.unwrap_or({
            let custom = EngineOptions {
                margin_ms: EngineOptions::AUTO.margin_ms,
                cable_delay: CableDelay::Estimate,
                ..self.custom_options()
            };
            if custom == EngineOptions::AUTO {
                EnginePreset::Auto
            } else {
                EnginePreset::Custom
            }
        })
    }

    /// The capture channels the microphone path takes.
    pub fn input_channels(&self) -> InputChannels {
        match self.input_channels {
            InputChannelMode::Mono => InputChannels::Single(self.capture_channel.unwrap_or(0)),
            InputChannelMode::Mix => InputChannels::Mix,
            InputChannelMode::Stereo => InputChannels::Stereo,
        }
    }

    /// The playback endpoint the monitor should reach through the input's own
    /// ASIO driver, or `None` when it shouldn't. `default` is Windows' default
    /// output. What plays to the source of the headphone path is heard on its
    /// headphones, so those are meant then.
    pub fn direct_monitor<'a>(&'a self, default: Option<&'a str>) -> Option<&'a str> {
        if !(self.monitor_direct && self.monitor_enabled && self.engine().asio) {
            return None;
        }
        let device = self.monitor_device_id.as_deref().or(default)?;
        let phones = &self.headphones;
        if phones.enabled && phones.source_device_id.as_deref() == Some(device) {
            return phones.output_device_id.as_deref();
        }
        Some(device)
    }

    /// The options the audio path runs with.
    pub fn engine(&self) -> EngineOptions {
        match self.preset() {
            EnginePreset::Auto => EngineOptions::AUTO,
            EnginePreset::Custom => self.custom_options(),
        }
    }

    fn set_custom_options(&mut self, options: EngineOptions) {
        self.low_latency = options.low_latency;
        self.exclusive_capture = options.exclusive_capture;
        self.exclusive_render = options.exclusive_render;
        self.asio = options.asio;
        self.asio_long_buffer = options.asio_long_buffer;
        self.margin_ms = options.margin_ms;
        self.cable_delay = options.cable_delay;
    }

    fn custom_options(&self) -> EngineOptions {
        EngineOptions {
            low_latency: self.low_latency,
            exclusive_capture: self.exclusive_capture,
            exclusive_render: self.exclusive_render,
            asio: self.asio,
            asio_long_buffer: self.asio_long_buffer,
            margin_ms: self.margin_ms,
            cable_delay: self.cable_delay,
        }
    }

    /// Records the current name of each saved endpoint whose ID `name_of`
    /// knows. `true` when a name changed and the settings should be saved.
    pub fn remember_names(&mut self, name_of: impl Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        for (id, name) in [
            (&self.capture_device_id, &mut self.capture_device_name),
            (&self.render_device_id, &mut self.render_device_name),
            (&self.monitor_device_id, &mut self.monitor_device_name),
        ] {
            let seen = match id {
                Some(id) => name_of(id),
                None => {
                    // Following the default: no name to keep.
                    if name.is_some() {
                        *name = None;
                        changed = true;
                    }
                    continue;
                }
            };
            if let Some(seen) = seen
                && name.as_deref() != Some(seen.as_str())
            {
                *name = Some(seen);
                changed = true;
            }
        }
        changed
    }

    /// Brings values read from disk back into range.
    fn sanitize(&mut self) {
        self.engine_preset = Some(self.preset());
        if !self.margin_ms.is_finite() {
            self.margin_ms = EngineOptions::AUTO.margin_ms;
        }
        self.margin_ms = self.margin_ms.clamp(0.0, MARGIN_MS_MAX);
        if self.chain.validate().is_err() {
            self.chain = ChainConfig::default();
        }
        if !self.gain_db.is_finite() {
            self.gain_db = 0.0;
        }
        self.gain_db = self.gain_db.clamp(GAIN_DB_MIN, GAIN_DB_MAX);
        self.headphones.sanitize();
        self.gain_lock_level = self.gain_lock_level.take().filter(|held| {
            held.level.is_finite()
                && (0.0..=1.0).contains(&held.level)
                && !held.device_id.is_empty()
        });
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
struct SettingsFile {
    version: u32,
    audio: AudioSettings,
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            audio: AudioSettings::default(),
        }
    }
}

/// `%APPDATA%\MicChain\settings.json`.
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|root| PathBuf::from(root).join("MicChain").join("settings.json"))
}

/// Loads settings. A missing file is normal and yields the defaults. From a
/// file this engine does not fully understand it takes everything it does,
/// and says what was wrong; the file is kept beside it as
/// `settings.unreadable.json`, because the next save replaces it.
pub fn load(path: &Path) -> (AudioSettings, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (AudioSettings::default(), None);
        }
        Err(error) => return (AudioSettings::default(), Some(error.to_string())),
    };
    let (mut audio, problem) = match serde_json::from_str::<SettingsFile>(&text) {
        Ok(file) if file.version > SETTINGS_VERSION => {
            let problem = format!(
                "settings version {} is newer than this engine understands",
                file.version
            );
            (file.audio, Some(problem))
        }
        Ok(file) => (file.audio, None),
        Err(error) => (understood(&text), Some(error.to_string())),
    };
    if problem.is_some() {
        let _ = fs::copy(path, path.with_extension("unreadable.json"));
    }
    audio.sanitize();
    (audio, problem)
}

/// The parts of a settings file this engine can read: a value or an effect
/// from another version costs only itself, not every setting.
fn understood(text: &str) -> AudioSettings {
    let read = |value: &Value| serde_json::from_value::<AudioSettings>(value.clone());
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|file| {
            let defaults = serde_json::to_value(AudioSettings::default()).ok()?;
            read(&readable(defaults, file.get("audio")?, &|v| {
                read(v).is_ok()
            }))
            .ok()
        })
        .unwrap_or_default()
}

/// `given`, with each part that `reads` refuses taken from `base` instead, or
/// left out of a list.
fn readable(base: Value, given: &Value, reads: &dyn Fn(&Value) -> bool) -> Value {
    if reads(given) {
        return given.clone();
    }
    match (base, given) {
        (Value::Object(mut fields), Value::Object(given)) => {
            for (name, value) in given {
                let with = |value: &Value| {
                    let mut fields = fields.clone();
                    fields.insert(name.clone(), value.clone());
                    Value::Object(fields)
                };
                let base = fields.get(name).cloned().unwrap_or_default();
                let kept = readable(base, value, &|value| reads(&with(value)));
                if reads(&with(&kept)) {
                    fields.insert(name.clone(), kept);
                }
            }
            Value::Object(fields)
        }
        (Value::Array(_), Value::Array(given)) => {
            let mut kept = Vec::new();
            for value in given {
                kept.push(value.clone());
                if !reads(&Value::Array(kept.clone())) {
                    kept.pop();
                }
            }
            Value::Array(kept)
        }
        (base, _) => base,
    }
}

/// Writes `bytes` to `path` so that a crash or a power cut at any moment
/// leaves either the old file or the new one, whole.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("json.tmp");
    let mut file = fs::File::create(&temporary)?;
    io::Write::write_all(&mut file, bytes)?;
    // Without this Windows may put the new name on disk before the contents.
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// Writes the settings; see [`write_atomically`].
pub fn save(path: &Path, audio: &AudioSettings) -> io::Result<()> {
    let file = SettingsFile {
        version: SETTINGS_VERSION,
        audio: audio.clone(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    write_atomically(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(json: &str) -> AudioSettingsPatch {
        serde_json::from_str(json).unwrap()
    }

    fn temp_file(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "micchain-settings-test-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&folder);
        folder.join("settings.json")
    }

    fn headphone_patch(json: &str) -> HeadphoneSettingsPatch {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn headphone_devices_reopen_the_path_and_volume_does_not() {
        let mut headphones = HeadphoneSettings {
            source_device_name: Some("CABLE Input".into()),
            ..HeadphoneSettings::default()
        };
        assert_eq!(
            headphones
                .apply(headphone_patch(
                    r#"{"sourceDeviceId": "cable", "outputDeviceId": "phones"}"#
                ))
                .unwrap(),
            PatchEffect::Streams
        );
        // A name belongs to the ID it was seen with.
        assert_eq!(headphones.source_device_name, None);
        assert_eq!(
            headphones
                .apply(headphone_patch(r#"{"gainDb": -6}"#))
                .unwrap(),
            PatchEffect::Levels
        );
        assert_eq!(
            headphones
                .apply(headphone_patch(r#"{"enabled": true}"#))
                .unwrap(),
            PatchEffect::Streams
        );
        assert_eq!(
            headphones
                .apply(headphone_patch(r#"{"enabled": true}"#))
                .unwrap(),
            PatchEffect::Nothing
        );
        assert!(
            headphones
                .apply(headphone_patch(r#"{"gainDb": 99}"#))
                .is_err()
        );
        assert!(serde_json::from_str::<HeadphoneSettingsPatch>(r#"{"chain": {}}"#).is_err());
        assert_eq!(headphones.gain_db, -6.0);
        // Moving the Windows output does not reopen the path; null leaves it.
        assert_eq!(
            headphones
                .apply(headphone_patch(r#"{"routeWindowsOutput": true}"#))
                .unwrap(),
            PatchEffect::Levels
        );
        assert_eq!(
            headphones
                .apply(headphone_patch(r#"{"routeWindowsOutput": null}"#))
                .unwrap(),
            PatchEffect::Nothing
        );
        assert!(headphones.route_windows_output);
        // A patch can never claim the output was moved.
        assert!(
            serde_json::from_str::<HeadphoneSettingsPatch>(r#"{"windowsOutputMoved": null}"#)
                .is_err()
        );
    }

    #[test]
    fn the_headphone_path_never_loops_back_into_itself() {
        let mut headphones = HeadphoneSettings::default();
        assert!(headphones.device_problem(None).is_some());
        headphones.source_device_id = Some("phones".into());
        headphones.output_device_id = Some("phones".into());
        assert!(headphones.device_problem(None).unwrap().contains("loop"));
        headphones.source_device_id = Some("cable".into());
        assert_eq!(headphones.device_problem(None), None);
        // The microphone already plays to that cable.
        assert!(headphones.device_problem(Some("cable")).is_some());
        assert_eq!(headphones.device_problem(Some("other")), None);
    }

    #[test]
    fn the_headphone_chain_takes_built_in_effects_only() {
        use micchain_core::chain::{EffectConfig, EffectKind, PluginRef};
        let mut chain = ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind: EffectKind::Equalizer,
                gain_db: -4.0,
                frequency_hz: 3000.0,
                ..EffectConfig::default()
            }],
        };
        assert_eq!(HeadphoneSettings::check_chain(&chain), Ok(()));
        chain.effects.push(EffectConfig {
            kind: EffectKind::Plugin,
            plugin: Some(PluginRef {
                path: "C:/x.vst3".into(),
                class_id: "0".repeat(32),
                ..PluginRef::default()
            }),
            ..EffectConfig::default()
        });
        // A valid chain for the microphone, but not for the headphones.
        assert_eq!(chain.validate(), Ok(()));
        assert!(HeadphoneSettings::check_chain(&chain).is_err());
        chain.effects.pop();
        chain.effects.push(EffectConfig {
            kind: EffectKind::NoiseSuppression,
            ..EffectConfig::default()
        });
        assert!(HeadphoneSettings::check_chain(&chain).is_err());
    }

    #[test]
    fn settings_from_before_headphones_load_with_them_off() {
        let path = temp_file("before-headphones");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"version": 1, "audio": {"enabled": true, "gainDb": -3}}"#,
        )
        .unwrap();
        let (settings, problem) = load(&path);
        assert_eq!(problem, None);
        assert!(settings.enabled);
        assert_eq!(settings.headphones, HeadphoneSettings::default());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_absent_field_is_left_alone_and_null_resets_it() {
        let mut settings = AudioSettings {
            capture_device_id: Some("mic".into()),
            render_device_id: Some("phones".into()),
            ..AudioSettings::default()
        };

        let effect = settings
            .apply(patch(r#"{"captureDeviceId": null}"#))
            .unwrap();

        assert_eq!(effect, PatchEffect::Streams);
        assert_eq!(settings.capture_device_id, None);
        assert_eq!(settings.render_device_id.as_deref(), Some("phones"));
    }

    #[test]
    fn level_changes_do_not_require_reopening_streams() {
        let mut settings = AudioSettings::default();
        assert_eq!(
            settings
                .apply(patch(r#"{"gainDb": -6, "muted": true}"#))
                .unwrap(),
            PatchEffect::Levels
        );
        assert_eq!(
            settings
                .apply(patch(r#"{"gainDb": -6, "muted": true}"#))
                .unwrap(),
            PatchEffect::Nothing
        );
        // The input channels switch live, without reopening the input.
        assert_eq!(
            settings.apply(patch(r#"{"captureChannel": 1}"#)).unwrap(),
            PatchEffect::Levels
        );
        assert_eq!(
            settings
                .apply(patch(r#"{"inputChannels": "mix"}"#))
                .unwrap(),
            PatchEffect::Levels
        );
    }

    #[test]
    fn input_channels_default_to_mono_from_the_first_input() {
        let settings = AudioSettings::default();
        assert_eq!(settings.input_channels, InputChannelMode::Mono);
        assert_eq!(settings.input_channels(), InputChannels::Single(0));
        // Files from before the setting get the same default, and a saved
        // channel stays the one taken.
        let old: AudioSettings = serde_json::from_str(r#"{"captureChannel": null}"#).unwrap();
        assert_eq!(old.input_channels(), InputChannels::Single(0));
        let old: AudioSettings = serde_json::from_str(r#"{"captureChannel": 3}"#).unwrap();
        assert_eq!(old.input_channels(), InputChannels::Single(3));
    }

    #[test]
    fn each_input_channel_mode_maps_to_what_the_capture_side_takes() {
        let mut settings = AudioSettings::default();
        settings
            .apply(patch(r#"{"inputChannels": "mono", "captureChannel": 1}"#))
            .unwrap();
        assert_eq!(settings.input_channels(), InputChannels::Single(1));
        settings
            .apply(patch(r#"{"inputChannels": "mix"}"#))
            .unwrap();
        assert_eq!(settings.input_channels(), InputChannels::Mix);
        assert_eq!(
            settings.capture_channel,
            Some(1),
            "kept for going back to mono"
        );
        settings
            .apply(patch(r#"{"inputChannels": "stereo"}"#))
            .unwrap();
        assert_eq!(settings.input_channels(), InputChannels::Stereo);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["inputChannels"], "stereo");
        assert!(
            serde_json::from_str::<AudioSettingsPatch>(r#"{"inputChannels": "left"}"#).is_err()
        );
    }

    #[test]
    fn a_client_that_only_knows_capture_channel_keeps_its_meaning() {
        let mut settings = AudioSettings::default();
        settings
            .apply(patch(r#"{"inputChannels": "mix"}"#))
            .unwrap();
        // Sending the stored channel back (as the mute button does) is no change.
        assert_eq!(
            settings
                .apply(patch(r#"{"captureChannel": null, "muted": false}"#))
                .unwrap(),
            PatchEffect::Levels
        );
        assert_eq!(settings.input_channels, InputChannelMode::Mix);
        // Picking a channel means that channel alone.
        settings.apply(patch(r#"{"captureChannel": 1}"#)).unwrap();
        assert_eq!(settings.input_channels(), InputChannels::Single(1));
        // Going back to null meant every channel.
        settings
            .apply(patch(r#"{"captureChannel": null}"#))
            .unwrap();
        assert_eq!(settings.input_channels(), InputChannels::Stereo);
        // A named mode wins over the inference.
        settings
            .apply(patch(r#"{"captureChannel": 0, "inputChannels": "mix"}"#))
            .unwrap();
        assert_eq!(settings.input_channels(), InputChannels::Mix);
    }

    #[test]
    fn an_asio_driver_choice_reopens_the_input_and_a_long_buffer_is_custom() {
        let mut settings = AudioSettings::default();
        assert_eq!(
            settings
                .apply(patch(r#"{"asioDriver": " ASIO4ALL v2 "}"#))
                .unwrap(),
            PatchEffect::Streams
        );
        assert_eq!(settings.asio_driver.as_deref(), Some("ASIO4ALL v2"));
        // The driver is a device choice: Auto stays Auto.
        assert_eq!(settings.preset(), EnginePreset::Auto);
        assert!(!settings.engine().asio_long_buffer);
        assert_eq!(
            settings
                .apply(patch(r#"{"asioLongBuffer": true}"#))
                .unwrap(),
            PatchEffect::Streams
        );
        assert_eq!(settings.preset(), EnginePreset::Custom);
        assert!(settings.engine().asio_long_buffer);
        settings.apply(patch(r#"{"asioDriver": null}"#)).unwrap();
        assert_eq!(settings.asio_driver, None);
        settings.apply(patch(r#"{"asioDriver": ""}"#)).unwrap();
        assert_eq!(settings.asio_driver, None);
    }

    #[test]
    fn an_asio_buffer_choice_reopens_the_input_and_keeps_the_preset() {
        let mut settings = AudioSettings::default();
        assert_eq!(settings.asio_buffer, BufferChoice::Balanced);
        assert_eq!(
            settings
                .apply(patch(r#"{"asioBuffer": "lowest"}"#))
                .unwrap(),
            PatchEffect::Streams,
            "a new size is only given to a stopped driver"
        );
        assert_eq!(settings.asio_buffer, BufferChoice::Lowest);
        // Like the driver, the buffer is a device choice: Auto stays Auto.
        assert_eq!(settings.preset(), EnginePreset::Auto);
        assert_eq!(
            settings
                .apply(patch(r#"{"asioBuffer": "lowest"}"#))
                .unwrap(),
            PatchEffect::Nothing
        );
        // The mute button sends everything but the buffer: it stays.
        settings.apply(patch(r#"{"muted": false}"#)).unwrap();
        assert_eq!(settings.asio_buffer, BufferChoice::Lowest);
        assert!(serde_json::from_str::<AudioSettingsPatch>(r#"{"asioBuffer": "huge"}"#).is_err());
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["asioBuffer"], "lowest");
    }

    #[test]
    fn a_settings_file_from_before_the_asio_buffer_keeps_the_panels_size() {
        let old =
            r#"{"version":1,"asio":true,"asioDriver":null,"asioLongBuffer":false,"enabled":true}"#;
        let settings: AudioSettings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.asio_buffer, BufferChoice::Balanced);
        assert!(settings.asio);
    }

    #[test]
    fn out_of_range_gain_and_unknown_fields_are_rejected() {
        let mut settings = AudioSettings::default();
        assert!(settings.apply(patch(r#"{"gainDb": 99}"#)).is_err());
        assert_eq!(settings, AudioSettings::default());
        assert!(serde_json::from_str::<AudioSettingsPatch>(r#"{"gain": 1}"#).is_err());
    }

    #[test]
    fn settings_round_trip_through_the_file() {
        let path = temp_file("round-trip");
        let settings = AudioSettings {
            enabled: true,
            capture_device_id: Some("{0.0.1}.{abc}".into()),
            capture_channel: Some(0),
            gain_db: -3.5,
            ..AudioSettings::default()
        };

        save(&path, &settings).unwrap();

        assert_eq!(load(&path), (settings.clone(), None));
        // Saving over an existing file must replace it on Windows too.
        let changed = AudioSettings {
            gain_db: -12.0,
            ..settings
        };
        save(&path, &changed).unwrap();
        assert_eq!(load(&path), (changed, None));
    }

    #[test]
    fn a_missing_file_gives_defaults_without_complaint() {
        assert_eq!(
            load(&temp_file("missing")),
            (AudioSettings::default(), None)
        );
    }

    #[test]
    fn a_corrupt_or_too_new_file_gives_defaults_with_a_reason() {
        let path = temp_file("corrupt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        fs::write(&path, "{ not json").unwrap();
        let (settings, problem) = load(&path);
        assert_eq!(settings, AudioSettings::default());
        assert!(problem.is_some());
        let kept = path.with_extension("unreadable.json");
        assert_eq!(fs::read_to_string(kept).unwrap(), "{ not json");

        fs::write(&path, r#"{"version": 999, "audio": {"enabled": true}}"#).unwrap();
        let (settings, problem) = load(&path);
        assert!(settings.enabled, "what it understands is kept");
        assert!(problem.unwrap().contains("newer"));
    }

    #[test]
    fn a_value_from_another_version_costs_only_itself() {
        let path = temp_file("salvage");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // As when going back to an engine that lacks an effect.
        let text = r#"{"version": 1, "audio": {
            "enabled": true, "gainDb": 3.0, "captureDeviceId": "{mic}",
            "enginePreset": "fromTheFuture", "marginMs": "not a number",
            "chain": {"bypassed": true, "effects": [
                {"kind": "gain", "gainDb": 2.0},
                {"kind": "fromTheFuture"},
                {"kind": "highPass"}
            ]},
            "headphones": {"enabled": true, "chain": {"effects": [{"kind": "fromTheFuture"}]}}
        }}"#;
        fs::write(&path, text).unwrap();
        let (settings, problem) = load(&path);
        assert!(problem.unwrap().contains("fromTheFuture"));
        assert!(settings.enabled && settings.headphones.enabled);
        assert_eq!(settings.gain_db, 3.0);
        assert_eq!(settings.capture_device_id.as_deref(), Some("{mic}"));
        assert_eq!(settings.margin_ms, AudioSettings::default().margin_ms);
        assert!(settings.chain.bypassed);
        assert_eq!(settings.chain.effects.len(), 2);
        // The original stays readable after the next save.
        save(&path, &settings).unwrap();
        assert_eq!(load(&path).1, None);
        let kept = path.with_extension("unreadable.json");
        assert_eq!(fs::read_to_string(kept).unwrap(), text);
    }

    #[test]
    fn out_of_range_values_on_disk_are_clamped() {
        let path = temp_file("clamp");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"version": 1, "audio": {"gainDb": 500}}"#).unwrap();

        assert_eq!(load(&path).0.gain_db, GAIN_DB_MAX);
    }
    #[test]
    fn exclusive_mode_is_off_until_chosen_and_other_changes_keep_it() {
        let mut settings = AudioSettings::default();
        assert!(!settings.exclusive_capture && !settings.exclusive_render);
        let change = patch(r#"{"exclusiveCapture":true,"exclusiveRender":true}"#);
        assert_eq!(settings.apply(change).unwrap(), PatchEffect::Streams);
        // Like the app's mute button, which sends every other setting.
        let mute = patch(r#"{"captureDeviceId":null,"gainDb":0,"muted":false,"lowLatency":true}"#);
        assert_eq!(settings.apply(mute).unwrap(), PatchEffect::Levels);
        assert!(settings.exclusive_capture && settings.exclusive_render);
        let path = temp_file("exclusive");
        save(&path, &settings).unwrap();
        assert_eq!(load(&path), (settings, None));
    }

    #[test]
    fn auto_runs_its_own_options_and_custom_keeps_the_users() {
        let mut settings = AudioSettings::default();
        assert_eq!(settings.preset(), EnginePreset::Auto);
        let custom =
            patch(r#"{"enginePreset":"custom","asio":false,"marginMs":4,"cableDelay":"measure"}"#);
        assert_eq!(settings.apply(custom).unwrap(), PatchEffect::Streams);
        assert_eq!(settings.engine().margin_ms, 4.0);
        assert!(!settings.engine().asio);
        // Back to Auto: Auto's options run, the user's are kept for later.
        let auto = patch(r#"{"enginePreset":"auto"}"#);
        assert_eq!(settings.apply(auto).unwrap(), PatchEffect::Streams);
        assert_eq!(settings.engine(), EngineOptions::AUTO);
        assert_eq!(settings.cable_delay, CableDelay::Measure);
        let again = patch(r#"{"enginePreset":"custom"}"#);
        settings.apply(again).unwrap();
        assert_eq!(settings.engine().cable_delay, CableDelay::Measure);
        assert!(settings.apply(patch(r#"{"marginMs":60}"#)).is_err());
    }

    #[test]
    fn selected_output_reopens_when_automatic_cable_policy_changes() {
        let mut settings = AudioSettings {
            render_device_id: Some("cable".into()),
            ..AudioSettings::default()
        };
        settings.set_custom_options(EngineOptions::AUTO);
        for mode in [EnginePreset::Custom, EnginePreset::Auto] {
            let change = AudioSettingsPatch {
                engine_preset: Some(mode),
                ..Default::default()
            };
            assert_eq!(settings.apply(change).unwrap(), PatchEffect::Streams);
            assert_eq!(settings.engine(), EngineOptions::AUTO);
        }
    }

    #[test]
    fn auto_stays_auto_when_the_stored_options_are_sent_back() {
        let mut settings = AudioSettings::default();
        settings
            .apply(patch(r#"{"enginePreset":"custom","lowLatency":false}"#))
            .unwrap();
        settings.apply(patch(r#"{"enginePreset":"auto"}"#)).unwrap();
        // The mute button sends the stored option along, unchanged.
        let mute = patch(r#"{"muted":false,"lowLatency":false}"#);
        assert_eq!(settings.apply(mute).unwrap(), PatchEffect::Levels);
        assert_eq!(settings.preset(), EnginePreset::Auto);
        // A change from an app that knows no presets is a choice of Custom.
        let change = patch(r#"{"exclusiveRender":true}"#);
        assert_eq!(settings.apply(change).unwrap(), PatchEffect::Streams);
        assert_eq!(settings.preset(), EnginePreset::Custom);
        assert_eq!(
            settings.engine(),
            EngineOptions {
                exclusive_render: true,
                ..EngineOptions::AUTO
            }
        );
    }

    #[test]
    fn settings_from_before_presets_keep_what_they_ran() {
        let path = temp_file("presets");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"version":1,"audio":{"lowLatency":true,"asio":true}}"#,
        )
        .unwrap();
        let (settings, _) = load(&path);
        assert_eq!(settings.engine_preset, Some(EnginePreset::Auto));
        fs::write(&path, r#"{"version":1,"audio":{"exclusiveCapture":true}}"#).unwrap();
        let (settings, _) = load(&path);
        assert_eq!(settings.engine_preset, Some(EnginePreset::Custom));
        assert!(settings.engine().exclusive_capture);
        assert_eq!(load(&path).0, settings);
    }

    #[test]
    fn device_names_are_kept_beside_their_ids_and_old_files_gain_them() {
        let path = temp_file("names");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A file from before names were saved.
        fs::write(
            &path,
            r#"{"version":1,"audio":{"captureDeviceId":"{focus}","captureChannel":0}}"#,
        )
        .unwrap();
        let (mut settings, problem) = load(&path);
        assert!(problem.is_none());
        assert_eq!(settings.capture_device_name, None);
        let names =
            |id: &str| (id == "{focus}").then(|| "Analogue 1 + 2 (Focusrite USB Audio)".to_owned());
        assert!(settings.remember_names(names));
        assert!(
            !settings.remember_names(names),
            "nothing new the second time"
        );
        save(&path, &settings).unwrap();
        let (loaded, _) = load(&path);
        assert_eq!(
            loaded.capture_device_name.as_deref(),
            Some("Analogue 1 + 2 (Focusrite USB Audio)")
        );
        assert_eq!(loaded.capture_channel, Some(0));
        // An ID that is not active keeps the name it was saved with.
        let mut settings = loaded;
        assert!(!settings.remember_names(|_| None));
        assert!(settings.capture_device_name.is_some());
        // Choosing another device drops the old name; the channel stays.
        settings
            .apply(patch(r#"{"captureDeviceId":"{evo}"}"#))
            .unwrap();
        assert_eq!(settings.capture_device_name, None);
        assert_eq!(settings.capture_channel, Some(0));
        settings
            .apply(patch(r#"{"captureDeviceId":null}"#))
            .unwrap();
        assert!(!settings.remember_names(|_| Some("x".into())));
    }

    #[test]
    fn monitoring_changes_preserve_the_primary_stream_configuration() {
        let mut settings = AudioSettings::default();
        let effect = settings
            .apply(patch(
                r#"{"monitorEnabled":true,"monitorDeviceId":"headphones"}"#,
            ))
            .unwrap();
        assert_eq!(effect, PatchEffect::Monitoring);
        assert!(settings.monitor_enabled);
        assert!(settings.muted);
        assert_eq!(settings.capture_device_id, None);
        assert_eq!(settings.render_device_id, None);
    }

    #[test]
    fn legacy_settings_and_presets_keep_their_audio_intent() {
        let path = temp_file("legacy-monitor");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"version":1,"audio":{"gainDb":-12,"muted":true,"enabled":false,"chain":{"bypassed":false,"effects":[]}}}"#).unwrap();
        let (mut settings, problem) = load(&path);
        assert!(problem.is_none());
        assert_eq!(settings.gain_db, -12.0);
        assert!(!settings.monitor_enabled);
        settings.monitor_enabled = true;
        settings.monitor_device_id = Some("headphones".into());
        save(&path, &settings).unwrap();
        assert_eq!(load(&path), (settings, None));
    }

    #[test]
    fn a_direct_monitor_means_the_headphones_that_are_heard() {
        let mut settings = AudioSettings {
            monitor_enabled: true,
            ..Default::default()
        };
        assert_eq!(settings.direct_monitor(Some("speakers")), None);
        assert_eq!(
            settings.apply(patch(r#"{"monitorDirect":true}"#)).unwrap(),
            PatchEffect::Monitoring
        );
        assert_eq!(settings.direct_monitor(Some("speakers")), Some("speakers"));
        assert_eq!(settings.direct_monitor(None), None);
        settings.monitor_device_id = Some("phones".into());
        assert_eq!(settings.direct_monitor(Some("speakers")), Some("phones"));
        // Windows plays to a cable that yap plays on the headphones.
        settings.monitor_device_id = None;
        settings.headphones.enabled = true;
        settings.headphones.source_device_id = Some("cable".into());
        settings.headphones.output_device_id = Some("phones".into());
        assert_eq!(settings.direct_monitor(Some("cable")), Some("phones"));
        assert_eq!(settings.direct_monitor(Some("phones")), Some("phones"));
        settings.monitor_enabled = false;
        assert_eq!(settings.direct_monitor(Some("cable")), None);
        settings.monitor_enabled = true;
        settings.apply(patch(r#"{"asio":false}"#)).unwrap();
        assert_eq!(settings.direct_monitor(Some("cable")), None);
    }

    #[test]
    fn the_monitor_hears_the_whole_chain_in_older_files_and_a_tap_survives_a_save() {
        let path = temp_file("monitor-tap");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"version":1,"audio":{"monitorEnabled":true,"monitorDeviceId":"phones"}}"#,
        )
        .unwrap();
        let (mut settings, problem) = load(&path);
        assert!(problem.is_none());
        assert_eq!(settings.monitor_tap, MonitorTap::FullChain);
        assert!(settings.monitor_enabled);

        // Taken live: the streams are not reopened for it.
        let effect = settings
            .apply(patch(r#"{"monitorTap":"skipSlow"}"#))
            .unwrap();
        assert_eq!(effect, PatchEffect::Levels);
        assert_eq!(settings.monitor_tap, MonitorTap::SkipSlow);
        assert_eq!(settings.preset(), EnginePreset::Auto);
        assert_eq!(
            settings
                .apply(patch(r#"{"monitorTap":"skipSlow"}"#))
                .unwrap(),
            PatchEffect::Nothing
        );
        settings
            .apply(patch(r#"{"monitorTap":"micOnly"}"#))
            .unwrap();
        save(&path, &settings).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains(r#""monitorTap": "micOnly""#)
        );
        assert_eq!(load(&path), (settings, None));
        assert!(serde_json::from_str::<AudioSettingsPatch>(r#"{"monitorTap":"fastest"}"#).is_err());
    }

    #[test]
    fn gain_lock_is_off_in_older_files_and_survives_a_save() {
        let path = temp_file("gain-lock");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"version":1,"audio":{"gainDb":-3,"enabled":true}}"#,
        )
        .unwrap();
        let (mut settings, problem) = load(&path);
        assert!(problem.is_none());
        assert!(!settings.gain_lock);
        assert_eq!(settings.gain_lock_level, None);
        settings.gain_lock = true;
        settings.gain_lock_level = Some(HeldLevel {
            device_id: "{mic}".into(),
            level: 0.72,
        });
        save(&path, &settings).unwrap();
        assert_eq!(load(&path), (settings, None));
    }

    #[test]
    fn turning_the_gain_lock_on_or_off_forgets_the_held_level() {
        let mut settings = AudioSettings {
            gain_lock_level: Some(HeldLevel {
                device_id: "{mic}".into(),
                level: 0.4,
            }),
            ..AudioSettings::default()
        };
        assert_eq!(
            settings.apply(patch(r#"{"gainLock":true}"#)).unwrap(),
            PatchEffect::Levels
        );
        assert!(settings.gain_lock);
        assert_eq!(settings.gain_lock_level, None, "on holds the level of now");

        // A client sending its whole configuration again changes nothing.
        settings.gain_lock_level = Some(HeldLevel {
            device_id: "{mic}".into(),
            level: 0.6,
        });
        assert_eq!(
            settings
                .apply(patch(r#"{"gainLock":true,"gainDb":0}"#))
                .unwrap(),
            PatchEffect::Nothing
        );
        assert!(settings.gain_lock_level.is_some());

        settings.apply(patch(r#"{"gainLock":false}"#)).unwrap();
        assert!(!settings.gain_lock);
        assert_eq!(settings.gain_lock_level, None);
    }

    #[test]
    fn a_held_level_belongs_to_its_input() {
        let held = HeldLevel {
            device_id: "{mic}".into(),
            level: 0.5,
        };
        assert_eq!(HeldLevel::for_device(Some(&held), "{mic}"), Some(0.5));
        assert_eq!(HeldLevel::for_device(Some(&held), "{other}"), None);
        assert_eq!(HeldLevel::for_device(None, "{mic}"), None);
    }

    #[test]
    fn a_damaged_held_level_is_dropped_on_load() {
        let path = temp_file("gain-lock-damaged");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"version":1,"audio":{"gainLock":true,"gainLockLevel":{"deviceId":"{mic}","level":7}}}"#,
        )
        .unwrap();
        let (settings, problem) = load(&path);
        assert!(problem.is_none());
        assert!(settings.gain_lock);
        assert_eq!(settings.gain_lock_level, None);
    }
}
