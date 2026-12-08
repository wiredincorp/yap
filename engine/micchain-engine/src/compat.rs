//! What yap saw the first time it used each plugin: how long the instance took
//! to load, the latency it reported, how its buses were wired and whether its
//! editor fit. Kept beside the settings so the plugin library can show it and
//! "Copy diagnostics" can list it. One record per plugin class; a plugin that
//! is updated (its module file changes) is recorded again.
//!
//! Nothing here leaves the machine.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use micchain_core::chain::PluginRef;
use serde::{Deserialize, Serialize};

use crate::host::EditorSize;
use crate::plugin_probe::MainLayout;

pub const COMPAT_FILE: &str = "plugin-compatibility.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorFit {
    /// All of the editor was visible in the space yap gave it.
    pub fits: bool,
    /// How far yap scaled it down to fit; 1 is its own size.
    pub zoom: f32,
    pub resizable: bool,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatRecord {
    pub path: String,
    pub class_id: String,
    pub name: String,
    pub vendor: String,
    /// Size and modification time of the module file, to notice updates.
    pub module: String,
    /// When it was first loaded, in seconds since 1970 (UTC).
    pub first_loaded: u64,
    pub engine_version: String,
    /// Creating, initializing and connecting the instance, in milliseconds.
    pub load_ms: u32,
    /// The isolated check in a child process before that, when it ran.
    pub probe_ms: Option<u32>,
    /// "stereo", "mono", "mono in, stereo out" or "stereo in, mono out".
    pub layout: String,
    /// The latency it reported once processing was set up.
    pub latency_samples: Option<u32>,
    /// The sample rate `latency_samples` is at.
    pub latency_rate: Option<u32>,
    /// What happened the first time its editor was shown inside yap.
    pub editor: Option<EditorFit>,
}

impl CompatRecord {
    /// One line for people: "loaded in 420 ms · 2037 samples latency · editor fits".
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("loaded in {} ms", self.load_ms)];
        if let Some(probe) = self.probe_ms {
            parts.push(format!("checked in {probe} ms"));
        }
        match (self.latency_samples, self.latency_rate) {
            (Some(0), _) => parts.push("no latency".into()),
            (Some(samples), Some(rate)) if rate > 0 => parts.push(format!(
                "{samples} samples latency ({:.1} ms)",
                f64::from(samples) * 1000.0 / f64::from(rate)
            )),
            (Some(samples), _) => parts.push(format!("{samples} samples latency")),
            (None, _) => {}
        }
        if self.layout != "stereo" {
            parts.push(self.layout.clone());
        }
        parts.push(match &self.editor {
            None => "editor not opened yet".into(),
            Some(fit) if fit.fits && fit.zoom >= 0.999 => "editor fits".into(),
            Some(fit) if fit.fits => format!("editor fits at {:.0}%", fit.zoom * 100.0),
            Some(_) => "editor does not fit".into(),
        });
        parts.join(" · ")
    }
}

#[derive(Default)]
struct Inner {
    file: Option<PathBuf>,
    records: BTreeMap<String, CompatRecord>,
    /// Instance ID to record key, for instances loaded in this run.
    instances: HashMap<String, String>,
}

/// Shared between the plugin manager, which loads plugins, and the server,
/// which shows editors.
#[derive(Clone, Default)]
pub struct CompatStore {
    inner: Arc<Mutex<Inner>>,
}

fn key(path: &str, class: &str) -> String {
    format!("{path}|{}", class.to_ascii_uppercase())
}

impl CompatStore {
    /// Reads the records in `folder`, or keeps them in memory with `None`.
    pub fn open(folder: Option<&Path>) -> Self {
        let file = folder.map(|folder| folder.join(COMPAT_FILE));
        let records = file
            .as_ref()
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str::<Vec<CompatRecord>>(&text).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|record| (key(&record.path, &record.class_id), record))
            .collect();
        Self {
            inner: Arc::new(Mutex::new(Inner {
                file,
                records,
                instances: HashMap::new(),
            })),
        }
    }

    /// Whether `plugin` at module identity `module` still needs a record.
    pub fn is_new(&self, plugin: &PluginRef, module: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        inner
            .records
            .get(&key(&plugin.path, &plugin.class_id))
            .is_none_or(|record| record.module != module)
    }

    /// Notes that instance `plugin.id` is loaded, and records its first load.
    pub fn loaded(
        &self,
        plugin: &PluginRef,
        module: &str,
        load: Duration,
        probe: Option<Duration>,
        layout: MainLayout,
    ) {
        let key = key(&plugin.path, &plugin.class_id);
        let mut inner = self.inner.lock().unwrap();
        inner.instances.insert(plugin.id.clone(), key.clone());
        if inner
            .records
            .get(&key)
            .is_some_and(|record| record.module == module)
        {
            return;
        }
        let millis = |time: Duration| u32::try_from(time.as_millis()).unwrap_or(u32::MAX);
        inner.records.insert(
            key,
            CompatRecord {
                path: plugin.path.clone(),
                class_id: plugin.class_id.to_ascii_uppercase(),
                name: plugin.name.clone(),
                vendor: plugin.vendor.clone(),
                module: module.to_owned(),
                first_loaded: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |time| time.as_secs()),
                engine_version: env!("CARGO_PKG_VERSION").to_owned(),
                load_ms: millis(load),
                probe_ms: probe.map(millis),
                layout: layout.describe().to_owned(),
                latency_samples: None,
                latency_rate: None,
                editor: None,
            },
        );
        save(&inner);
    }

    /// Records the latency instance `id` reported, if its plugin has none yet.
    pub fn latency(&self, id: &str, samples: u32, rate: u32) {
        self.update(id, |record| {
            if record.latency_samples.is_some() {
                return false;
            }
            record.latency_samples = Some(samples);
            record.latency_rate = Some(rate);
            true
        });
    }

    /// Records how instance `id`'s embedded editor fit, the first time.
    pub fn editor(&self, id: &str, size: &EditorSize) {
        self.update(id, |record| {
            if record.editor.is_some() {
                return false;
            }
            record.editor = Some(EditorFit {
                fits: size.fits,
                zoom: size.zoom,
                resizable: size.resizable,
                width: size.width,
                height: size.height,
            });
            true
        });
    }

    /// Every record, by plugin name.
    pub fn list(&self) -> Vec<CompatRecord> {
        let inner = self.inner.lock().unwrap();
        let mut records: Vec<_> = inner.records.values().cloned().collect();
        records.sort_by_key(|record| record.name.to_lowercase());
        records
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut CompatRecord) -> bool) {
        let mut inner = self.inner.lock().unwrap();
        let Some(key) = inner.instances.get(id).cloned() else {
            return;
        };
        if inner.records.get_mut(&key).is_some_and(change) {
            save(&inner);
        }
    }
}

fn save(inner: &Inner) {
    let Some(file) = &inner.file else { return };
    let records: Vec<_> = inner.records.values().collect();
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let temporary = file.with_extension("json.tmp");
    if let Ok(text) = serde_json::to_string_pretty(&records)
        && std::fs::write(&temporary, text).is_ok()
    {
        let _ = std::fs::rename(&temporary, file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(id: &str) -> PluginRef {
        PluginRef {
            id: id.into(),
            path: r"C:\VST3\Reel ADT.vst3".into(),
            class_id: "415453565444725865656c2061647420".into(),
            name: "Reel ADT Mono/Stereo".into(),
            vendor: "Waves".into(),
            ..Default::default()
        }
    }

    fn size(fits: bool, zoom: f32) -> EditorSize {
        EditorSize {
            width: 800,
            height: 400,
            resizable: false,
            zoom,
            fits,
        }
    }

    #[test]
    fn the_first_load_is_recorded_and_kept_across_runs() {
        let folder = std::env::temp_dir().join(format!("micchain-compat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let store = CompatStore::open(Some(&folder));
        let layout = MainLayout {
            inputs: 1,
            outputs: 2,
        };
        assert!(store.is_new(&plugin("a"), "100|1"));
        store.loaded(
            &plugin("a"),
            "100|1",
            Duration::from_millis(420),
            Some(Duration::from_millis(900)),
            layout,
        );
        store.latency("a", 2037, 48_000);
        store.editor("a", &size(true, 0.8));
        // Later loads and editors do not replace what was seen first.
        store.loaded(
            &plugin("b"),
            "100|1",
            Duration::from_millis(5),
            None,
            layout,
        );
        store.latency("b", 1, 48_000);
        store.editor("b", &size(false, 1.0));
        assert!(!store.is_new(&plugin("c"), "100|1"));

        let records = CompatStore::open(Some(&folder)).list();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.load_ms, 420);
        assert_eq!(record.probe_ms, Some(900));
        assert_eq!(record.latency_samples, Some(2037));
        assert_eq!(record.class_id, "415453565444725865656C2061647420");
        assert_eq!(
            record.summary(),
            "loaded in 420 ms · checked in 900 ms · 2037 samples latency (42.4 ms) · mono in, stereo out · editor fits at 80%"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_updated_plugin_is_recorded_again() {
        let store = CompatStore::open(None);
        store.loaded(
            &plugin("a"),
            "100|1",
            Duration::from_millis(400),
            None,
            MainLayout::STEREO,
        );
        store.editor("a", &size(false, 1.0));
        assert!(store.is_new(&plugin("b"), "200|2"));
        store.loaded(
            &plugin("b"),
            "200|2",
            Duration::from_millis(30),
            None,
            MainLayout::STEREO,
        );
        let record = &store.list()[0];
        assert_eq!(record.load_ms, 30);
        assert_eq!(record.editor, None);
        assert_eq!(record.summary(), "loaded in 30 ms · editor not opened yet");
        // Unknown instances are ignored.
        store.latency("nobody", 5, 48_000);
        assert_eq!(store.list()[0].latency_samples, None);
    }
}
