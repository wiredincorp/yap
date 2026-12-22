//! Versioned preset documents. Imported UTF-8 text is retained verbatim.
use micchain_core::chain::ChainConfig;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub version: u32,
    pub name: String,
    pub chain: ChainConfig,
}

/// A name is also part of a file name, so it leaves out what Windows does.
pub fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.trim() != name
        || name.chars().count() > 64
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return Err("a preset name has 1 to 64 characters, without \\ / : * ? \" < > or |".into());
    }
    // Prefixing the filename also avoids Windows reserved device names.
    Ok(())
}

pub fn parse(text: &str) -> Result<Preset, String> {
    let preset: Preset = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if preset.version != 1 {
        return Err("unsupported preset version".into());
    }
    valid_name(&preset.name)?;
    preset.chain.validate()?;
    Ok(preset)
}

pub struct PresetStore {
    folder: Option<PathBuf>,
    documents: BTreeMap<String, String>,
    /// When each preset was last written, in milliseconds since the Unix epoch.
    modified: BTreeMap<String, u64>,
}

fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl PresetStore {
    pub fn open(folder: Option<PathBuf>) -> Self {
        let mut store = Self {
            folder,
            documents: BTreeMap::new(),
            modified: BTreeMap::new(),
        };
        if let Some(folder) = &store.folder
            && let Ok(entries) = fs::read_dir(folder)
        {
            for entry in entries.flatten() {
                if entry.path().extension().is_some_and(|e| e == "json")
                    && let Ok(metadata) = fs::metadata(entry.path())
                    && metadata.is_file()
                    && let Ok(text) = fs::read_to_string(entry.path())
                    && let Ok(preset) = parse(&text)
                {
                    if let Ok(time) = metadata.modified() {
                        store.modified.insert(preset.name.clone(), unix_ms(time));
                    }
                    store.documents.insert(preset.name, text);
                }
            }
        }
        store
    }
    pub fn list(&self) -> Vec<String> {
        self.documents.keys().cloned().collect()
    }
    /// When each listed preset was last written (ms since the Unix epoch); unknown ones are left out.
    pub fn modified(&self) -> &BTreeMap<String, u64> {
        &self.modified
    }
    pub fn export(&self, name: &str) -> Result<String, String> {
        valid_name(name)?;
        self.documents
            .get(name)
            .cloned()
            .ok_or_else(|| "preset not found".into())
    }
    pub fn import(&mut self, text: String) -> Result<Preset, String> {
        let preset = parse(&text)?;
        if let Some(folder) = &self.folder {
            fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            let path = folder.join(format!("preset-{}.json", preset.name));
            let temp = path.with_extension("tmp");
            fs::write(&temp, text.as_bytes()).map_err(|e| e.to_string())?;
            fs::rename(temp, path).map_err(|e| e.to_string())?;
        }
        // Windows keeps "Voice" and "voice" in one file, so the newer replaces the older.
        let lower = preset.name.to_lowercase();
        self.documents
            .retain(|name, _| name.to_lowercase() != lower);
        self.modified.retain(|name, _| name.to_lowercase() != lower);
        self.modified
            .insert(preset.name.clone(), unix_ms(SystemTime::now()));
        self.documents.insert(preset.name.clone(), text);
        Ok(preset)
    }
    /// Removes a saved preset and its file.
    pub fn delete(&mut self, name: &str) -> Result<(), String> {
        valid_name(name)?;
        if !self.documents.contains_key(name) {
            return Err("preset not found".into());
        }
        if let Some(folder) = &self.folder {
            let path = folder.join(format!("preset-{name}.json"));
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        self.documents.remove(name);
        self.modified.remove(name);
        Ok(())
    }
    pub fn save(&mut self, name: String, chain: ChainConfig) -> Result<Preset, String> {
        let mut text = serde_json::to_string_pretty(&Preset {
            version: 1,
            name,
            chain,
        })
        .map_err(|e| e.to_string())?;
        text.push('\n');
        self.import(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_of_any_size_and_number_survive_a_reopen() {
        let folder =
            std::env::temp_dir().join(format!("micchain-large-preset-{}", std::process::id()));
        let mut store = PresetStore::open(Some(folder.clone()));
        let mut chain: ChainConfig = serde_json::from_str(r#"{"bypassed":false,"effects":[{"kind":"plugin","plugin":{"path":"test.vst3","classId":"0123456789ABCDEF0123456789ABCDEF"}}]}"#).unwrap();
        let plugin = chain.effects[0].plugin.as_mut().unwrap();
        plugin.state = Some("AB+/".repeat(2 * 1024 * 1024));
        plugin.controller_state = Some("1234".repeat(32 * 1024));
        store.save("large".into(), chain.clone()).unwrap();
        let text = store.export("large").unwrap();
        assert!(text.len() > 8 * 1024 * 1024);
        assert_eq!(parse(&text).unwrap().chain, chain);

        for index in 0..200 {
            store
                .save(format!("small-{index}"), ChainConfig::default())
                .unwrap();
        }
        let reopened = PresetStore::open(Some(folder.clone()));
        assert_eq!(reopened.list().len(), 201);
        assert_eq!(reopened.export("large").unwrap(), text);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn imported_bytes_survive_export_and_disk_reopen() {
        let folder = std::env::temp_dir().join(format!("micchain-presets-{}", std::process::id()));
        let text = " { \"version\":1, \"name\":\"voice\", \"chain\":{\"bypassed\":false,\"effects\":[]} }\r\n";
        let mut store = PresetStore::open(Some(folder.clone()));
        store.import(text.into()).unwrap();
        assert_eq!(store.export("voice").unwrap().as_bytes(), text.as_bytes());
        let mut store = PresetStore::open(Some(folder.clone()));
        assert_eq!(store.export("voice").unwrap(), text);
        store.save("voice".into(), ChainConfig::default()).unwrap();
        assert_eq!(store.list(), ["voice"]);
        assert!(store.modified().get("voice").is_some_and(|&ms| ms > 0));
        fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn names_are_what_people_type_and_differ_by_more_than_case() {
        for name in ["My voice", "Café 2", "late-night_1"] {
            assert!(valid_name(name).is_ok(), "{name}");
        }
        for name in ["", " x", "a/b", "a\\b", "what?", "a\nb", &"x".repeat(65)] {
            assert!(valid_name(name).is_err(), "{name}");
        }
        let folder =
            std::env::temp_dir().join(format!("micchain-presets-case-{}", std::process::id()));
        let mut store = PresetStore::open(Some(folder.clone()));
        store.save("voice".into(), ChainConfig::default()).unwrap();
        store.save("Voice".into(), ChainConfig::default()).unwrap();
        assert_eq!(store.list(), ["Voice"]);
        assert_eq!(PresetStore::open(Some(folder.clone())).list(), ["Voice"]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn deleting_removes_the_document_and_its_file() {
        let folder =
            std::env::temp_dir().join(format!("micchain-presets-delete-{}", std::process::id()));
        let mut store = PresetStore::open(Some(folder.clone()));
        store.save("voice".into(), ChainConfig::default()).unwrap();
        store.save("bright".into(), ChainConfig::default()).unwrap();
        store.delete("voice").unwrap();
        assert_eq!(store.list(), ["bright"]);
        assert!(store.modified().get("voice").is_none());
        assert!(store.delete("voice").is_err());
        assert!(store.delete("../escape").is_err());
        let store = PresetStore::open(Some(folder.clone()));
        assert_eq!(store.list(), ["bright"]);
        fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn invalid_names_versions_and_parameters_are_rejected() {
        assert!(valid_name("../escape").is_err());
        assert!(
            parse(r#"{"version":2,"name":"voice","chain":{"bypassed":false,"effects":[]}}"#)
                .is_err()
        );
        assert!(parse(r#"{"version":1,"name":"voice","chain":{"bypassed":false,"effects":[{"gainDb":99}]}}"#).is_err());
    }
}
