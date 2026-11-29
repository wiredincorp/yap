//! Versioned preset documents. Imported UTF-8 text is retained verbatim.
use micchain_core::chain::ChainConfig;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};

pub const MAX_PRESET_BYTES: usize = 24 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub version: u32,
    pub name: String,
    pub chain: ChainConfig,
}

pub fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(
            "preset name must use 1-64 lowercase letters, digits, hyphens or underscores".into(),
        );
    }
    // Prefixing the filename also avoids Windows reserved device names.
    Ok(())
}

pub fn parse(text: &str) -> Result<Preset, String> {
    if text.len() > MAX_PRESET_BYTES {
        return Err("preset exceeds 24 KiB".into());
    }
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
}

impl PresetStore {
    pub fn open(folder: Option<PathBuf>) -> Self {
        let mut store = Self {
            folder,
            documents: BTreeMap::new(),
        };
        if let Some(folder) = &store.folder
            && let Ok(entries) = fs::read_dir(folder)
        {
            for entry in entries.flatten() {
                if store.documents.len() >= 128 {
                    break;
                }
                if entry.path().extension().is_some_and(|e| e == "json")
                    && fs::metadata(entry.path())
                        .is_ok_and(|m| m.is_file() && m.len() <= MAX_PRESET_BYTES as u64)
                    && let Ok(text) = fs::read_to_string(entry.path())
                    && let Ok(preset) = parse(&text)
                {
                    store.documents.insert(preset.name, text);
                }
            }
        }
        store
    }
    pub fn list(&self) -> Vec<String> {
        self.documents.keys().cloned().collect()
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
        if self.documents.len() >= 128 && !self.documents.contains_key(&preset.name) {
            return Err("at most 128 presets are allowed".into());
        }
        if let Some(folder) = &self.folder {
            fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            let path = folder.join(format!("preset-{}.json", preset.name));
            let temp = path.with_extension("tmp");
            fs::write(&temp, text.as_bytes()).map_err(|e| e.to_string())?;
            fs::rename(temp, path).map_err(|e| e.to_string())?;
        }
        self.documents.insert(preset.name.clone(), text);
        Ok(preset)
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
        fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn invalid_names_versions_and_parameters_are_rejected() {
        assert!(valid_name("../escape").is_err());
        assert!(valid_name("UPPER").is_err());
        assert!(
            parse(r#"{"version":2,"name":"voice","chain":{"bypassed":false,"effects":[]}}"#)
                .is_err()
        );
        assert!(parse(r#"{"version":1,"name":"voice","chain":{"bypassed":false,"effects":[{"gainDb":99}]}}"#).is_err());
    }
}
