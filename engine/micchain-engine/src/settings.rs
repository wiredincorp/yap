//! Engine settings, persisted as JSON so the microphone path comes back the
//! way it was left.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use micchain_core::chain::ChainConfig;
use serde::{Deserialize, Deserializer, Serialize};

pub const GAIN_DB_MIN: f32 = -60.0;
pub const GAIN_DB_MAX: f32 = 24.0;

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
    /// 0-based capture channel to use alone, or `null` for the device's own layout.
    pub capture_channel: Option<u16>,
    pub gain_db: f32,
    pub muted: bool,
    /// Ask each driver for its smallest shared-mode buffer.
    pub low_latency: bool,
    pub monitor_enabled: bool,
    pub monitor_device_id: Option<String>,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            chain: ChainConfig::default(),
            enabled: false,
            capture_device_id: None,
            render_device_id: None,
            capture_channel: None,
            gain_db: 0.0,
            muted: true,
            low_latency: true,
            monitor_enabled: false,
            monitor_device_id: None,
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
    pub gain_db: Option<f32>,
    pub muted: Option<bool>,
    pub low_latency: Option<bool>,
    pub monitor_enabled: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub monitor_device_id: Option<Option<String>>,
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
    /// Only level settings changed; a running stream can take them live.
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

        let before = self.clone();
        if let Some(id) = patch.capture_device_id {
            self.capture_device_id = id.filter(|id| !id.is_empty());
        }
        if let Some(id) = patch.render_device_id {
            self.render_device_id = id.filter(|id| !id.is_empty());
        }
        if let Some(channel) = patch.capture_channel {
            self.capture_channel = channel;
        }
        if let Some(low_latency) = patch.low_latency {
            self.low_latency = low_latency;
        }
        if let Some(enabled) = patch.monitor_enabled {
            self.monitor_enabled = enabled;
        }
        if let Some(device) = patch.monitor_device_id {
            self.monitor_device_id = device.filter(|v| !v.is_empty());
        }
        if let Some(gain_db) = patch.gain_db {
            self.gain_db = gain_db;
        }
        if let Some(muted) = patch.muted {
            self.muted = muted;
        }

        Ok(
            if self.capture_device_id != before.capture_device_id
                || self.render_device_id != before.render_device_id
                || self.capture_channel != before.capture_channel
                || self.low_latency != before.low_latency
            {
                PatchEffect::Streams
            } else if self.monitor_enabled != before.monitor_enabled
                || self.monitor_device_id != before.monitor_device_id
            {
                PatchEffect::Monitoring
            } else if *self != before {
                PatchEffect::Levels
            } else {
                PatchEffect::Nothing
            },
        )
    }

    /// Brings values read from disk back into range.
    fn sanitize(&mut self) {
        if self.chain.validate().is_err() {
            self.chain = ChainConfig::default();
        }
        if !self.gain_db.is_finite() {
            self.gain_db = 0.0;
        }
        self.gain_db = self.gain_db.clamp(GAIN_DB_MIN, GAIN_DB_MAX);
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

/// Loads settings. A missing file is normal and yields the defaults. An
/// unreadable one also yields the defaults, with the reason, so that a corrupt
/// file never keeps the engine from starting.
pub fn load(path: &Path) -> (AudioSettings, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (AudioSettings::default(), None);
        }
        Err(error) => return (AudioSettings::default(), Some(error.to_string())),
    };
    match serde_json::from_str::<SettingsFile>(&text) {
        Ok(file) if file.version > SETTINGS_VERSION => (
            AudioSettings::default(),
            Some(format!(
                "settings version {} is newer than this engine understands",
                file.version
            )),
        ),
        Ok(mut file) => {
            file.audio.sanitize();
            (file.audio, None)
        }
        Err(error) => (AudioSettings::default(), Some(error.to_string())),
    }
}

/// Writes settings through a temporary file so a crash mid-write cannot leave
/// a truncated settings file behind.
pub fn save(path: &Path, audio: &AudioSettings) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let file = SettingsFile {
        version: SETTINGS_VERSION,
        audio: audio.clone(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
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
        assert_eq!(
            settings.apply(patch(r#"{"captureChannel": 1}"#)).unwrap(),
            PatchEffect::Streams
        );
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

        fs::write(&path, r#"{"version": 999, "audio": {"enabled": true}}"#).unwrap();
        let (settings, problem) = load(&path);
        assert_eq!(settings, AudioSettings::default());
        assert!(problem.unwrap().contains("newer"));
    }

    #[test]
    fn out_of_range_values_on_disk_are_clamped() {
        let path = temp_file("clamp");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"version": 1, "audio": {"gainDb": 500}}"#).unwrap();

        assert_eq!(load(&path).0.gain_db, GAIN_DB_MAX);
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
}
