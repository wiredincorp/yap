//! Plugins outside the engine: which are installed, and a process of their
//! own for looking at one or previewing with it. If a plugin crashes or hangs
//! there, only that process ends.
//!
//! Only plugins yap itself has found are ever loaded. Their files are never
//! named by, or shown to, an agent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use micchain_core::chain::{
    ChainConfig, ChainProcessor, ChainUpdate, EffectKind, MAX_EFFECTS, PluginRef, SlotChange,
};
use micchain_engine::host::PluginHost;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use yap_voice::{Clip, render};

/// Big plugins read a lot from disk before they answer.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Installed {
    pub path: String,
    pub class_id: String,
    pub name: String,
    pub vendor: String,
    pub sub_categories: String,
}

impl Installed {
    pub fn view(&self) -> Value {
        json!({ "pluginId": self.class_id, "name": self.name, "vendor": self.vendor, "categories": self.sub_categories })
    }

    fn reference(&self) -> PluginRef {
        PluginRef {
            id: "look".into(),
            path: self.path.clone(),
            class_id: self.class_id.clone(),
            name: self.name.clone(),
            vendor: self.vendor.clone(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Plugins {
    /// What the app found when it last looked.
    pub list: PathBuf,
    /// The program that runs plugins: this one.
    pub worker: PathBuf,
}

/// Values set on an instance, by parameter ID.
pub type Values = BTreeMap<String, Vec<(u32, f64)>>;

#[derive(Serialize, Deserialize)]
enum Work {
    Look(PluginRef),
    Render {
        rate: u32,
        chain: ChainConfig,
        values: Values,
    },
}

#[derive(Serialize, Deserialize)]
struct Done {
    parameters: Vec<Value>,
    delay_ms: f64,
    cpu_percent: f64,
    longest_block_percent: f64,
}

pub struct Played {
    pub clip: Clip,
    pub cost: render::Cost,
}

fn to_bytes(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn from_bytes(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

impl Plugins {
    pub fn installed(&self) -> Result<Vec<Installed>, String> {
        let bytes = match std::fs::read(&self.list) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("yap's plugin list can't be read: {error}")),
        };
        serde_json::from_slice(&bytes).map_err(|e| format!("yap's plugin list can't be read: {e}"))
    }

    pub fn find(&self, id: &str) -> Result<Installed, String> {
        self.installed()?
            .into_iter()
            .find(|p| p.class_id.eq_ignore_ascii_case(id))
            .ok_or_else(|| {
                "no installed plugin has this pluginId. Search with list_plugins; if it isn't there, tell the user it isn't installed and use a built-in effect".into()
            })
    }

    /// The parameters of a plugin that is not in the chain, as it starts out.
    pub async fn look(&self, plugin: &Installed) -> Result<Vec<Value>, String> {
        Ok(self
            .run(&Work::Look(plugin.reference()), &[])
            .await?
            .0
            .parameters)
    }

    /// Plays a chain with plugins over a recording.
    pub async fn render(
        &self,
        clip: &Clip,
        chain: &ChainConfig,
        values: Values,
    ) -> Result<Played, String> {
        let work = Work::Render {
            rate: clip.rate,
            chain: chain.clone(),
            values,
        };
        let (done, stereo) = self.run(&work, &clip.stereo).await?;
        if stereo.len() != clip.stereo.len() {
            return Err("the preview came back incomplete".into());
        }
        Ok(Played {
            clip: Clip {
                rate: clip.rate,
                stereo,
            },
            cost: render::Cost {
                added_delay_ms: done.delay_ms,
                cpu_percent: done.cpu_percent,
                longest_block_percent: done.longest_block_percent,
                note: None,
            },
        })
    }

    async fn run(&self, work: &Work, sound: &[f32]) -> Result<(Done, Vec<f32>), String> {
        let failed = |e: std::io::Error| format!("the preview process can't be used: {e}");
        let folder = std::env::temp_dir().join(crate::new_id("yap-mcp"));
        std::fs::create_dir(&folder).map_err(failed)?;
        let _gone = Gone(folder.clone());
        std::fs::write(folder.join("work.json"), json!(work).to_string()).map_err(failed)?;
        std::fs::write(folder.join("in.raw"), to_bytes(sound)).map_err(failed)?;
        // A plugin may print; that must not end up between MCP's messages.
        let mut child = tokio::process::Command::new(&self.worker)
            .arg("--plugin-worker")
            .arg(&folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(failed)?;
        match tokio::time::timeout(PATIENCE, child.wait()).await {
            Err(_) => {
                let _ = child.kill().await;
                return Err(
                    "a plugin took too long, so the preview was stopped. yap is not affected"
                        .into(),
                );
            }
            Ok(status) => status.map_err(failed)?,
        };
        let answer = std::fs::read(folder.join("done.json")).map_err(|_| {
            "a plugin crashed while previewing. yap is not affected; leave this plugin out"
                .to_owned()
        })?;
        let done: Result<Done, String> =
            serde_json::from_slice(&answer).map_err(|e| e.to_string())?;
        let sound = std::fs::read(folder.join("out.raw")).unwrap_or_default();
        Ok((done?, from_bytes(&sound)))
    }
}

/// Deletes the folder with the sound in it, whatever happened.
struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What `--plugin-worker` does. Not for people.
pub async fn work(folder: &Path) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let work: Work =
        serde_json::from_slice(&std::fs::read(folder.join("work.json")).map_err(text)?)
            .map_err(|e| e.to_string())?;
    let done = do_work(work, folder).await;
    std::fs::write(folder.join("done.json"), json!(done).to_string()).map_err(text)
}

async fn do_work(work: Work, folder: &Path) -> Result<Done, String> {
    let (events, _keep) = tokio::sync::broadcast::channel(16);
    let host = PluginHost::start(events).map_err(|e| e.to_string())?;
    match work {
        Work::Look(plugin) => {
            host.load(plugin).await?;
            let parameters = host.parameters("look").await?;
            Ok(Done {
                parameters: parameters.iter().map(|p| json!(p)).collect(),
                delay_ms: 0.0,
                cpu_percent: 0.0,
                longest_block_percent: 0.0,
            })
        }
        Work::Render {
            rate,
            chain,
            values,
        } => {
            let stereo =
                from_bytes(&std::fs::read(folder.join("in.raw")).map_err(|e| e.to_string())?);
            let clip = Clip { rate, stereo };
            let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
            let mut order = Vec::new();
            let mut loaded = Vec::new();
            for effect in chain
                .effects
                .iter()
                .filter(|e| e.enabled && e.kind == EffectKind::Plugin)
            {
                let plugin = effect
                    .plugin
                    .clone()
                    .ok_or("a plugin is missing its reference")?;
                let (id, name) = (plugin.id.clone(), plugin.name.clone());
                let named = |e: String| format!("{name}: {e}");
                loaded.push((name.clone(), host.load(plugin).await.map_err(named)?));
                for (parameter, value) in values.get(&id).into_iter().flatten() {
                    host.set_parameter(&id, *parameter, *value)
                        .await
                        .map_err(named)?;
                }
                slots[order.len()] = SlotChange::Set(host.node(&id, rate).await.map_err(named)?);
                order.push(id);
            }
            let slot_of = |p: &PluginRef| order.iter().position(|id| *id == p.id);
            let prepare = || chain.prepare_with(rate, slot_of);
            let mut processor = ChainProcessor::new(prepare()?, rate);
            processor.apply(ChainUpdate {
                chain: prepare()?,
                slots,
            });
            let delay = loaded.iter().map(|(_, p)| p.current_latency()).sum();
            let out = render::render_with(&clip, &chain, &mut processor, delay)?;
            if let Some((name, _)) = loaded.iter().find(|(_, p)| p.fault().is_some()) {
                return Err(format!(
                    "{name} crashed while previewing. yap is not affected; leave this plugin out"
                ));
            }
            std::fs::write(folder.join("out.raw"), to_bytes(&out.clip.stereo))
                .map_err(|e| e.to_string())?;
            Ok(Done {
                parameters: Vec::new(),
                delay_ms: out.cost.added_delay_ms,
                cpu_percent: out.cost.cpu_percent,
                longest_block_percent: out.cost.longest_block_percent,
            })
        }
    }
}

/// Whether what an agent wants set is there, by both ID and title.
pub fn check_parameters(
    known: &[Value],
    wanted: &[crate::chain::ParameterSet],
) -> Result<(), String> {
    for want in wanted {
        let found = known
            .iter()
            .find(|p| p["id"].as_u64() == Some(u64::from(want.id)))
            .ok_or_else(|| {
                format!(
                    "there is no parameter {}; look it up with get_plugin_parameters",
                    want.id
                )
            })?;
        if found["title"].as_str() != Some(want.title.as_str()) {
            return Err(format!(
                "parameter {} is called {}, not {:?}",
                want.id, found["title"], want.title
            ));
        }
        if found["readOnly"] == json!(true) {
            return Err(format!(
                "{:?} only shows something; it can't be set",
                want.title
            ));
        }
    }
    Ok(())
}
