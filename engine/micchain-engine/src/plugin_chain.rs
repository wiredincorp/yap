//! Control-side bookkeeping for plugins in the live chain: which instances are
//! loaded, which audio slot each one uses, which nodes the running path has,
//! their saved state, and the safety checks around loading third-party code.
//!
//! Safety measures, in order:
//! 1. A plugin is first run in a disposable child process (`--probe-vst3`),
//!    which must initialize and process audio before the engine loads it.
//! 2. A plugin whose audio processing raises an exception is contained: its
//!    node bypasses it from then on, and it is quarantined here while the rest
//!    of the chain keeps running (see [`crate::host::crash`]).
//! 3. A marker file exists while plugins are loaded. If the engine finds it at
//!    startup, the previous engine died with plugins loaded (unless the whole
//!    PC restarted since, which is not a plugin's doing). When the crash
//!    site names the instance that was being called, only that instance is
//!    quarantined. Otherwise every plugin stays paused until the user resumes
//!    them. Either way a crashing plugin cannot put the engine into a crash loop.
//!
//! Quarantine is per instance and persists across restarts until the user
//! retries the instance (`plugins.resume` with its ID) or removes it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use micchain_core::chain::{
    ChainConfig, ChainUpdate, EffectKind, MAX_EFFECTS, PluginRef, SlotChange,
};
use serde::Serialize;

use crate::compat::CompatStore;
use crate::host::crash::{crash_key, describe_exception};
use crate::host::{LastCrashSite, PluginHost, STALLED};
use crate::{info, warn};

/// How long the isolated check may take before the plugin is rejected.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

const MARKER_FILE: &str = "plugins-active.marker";
const VERIFIED_FILE: &str = "plugins-verified.json";
const QUARANTINE_FILE: &str = "plugins-quarantined.json";

const BOOT_PREFIX: &str = "boot ";

/// Counts the times Windows started. `None` when it cannot be read.
fn boot_id() -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let (mut id, mut size) = (0u32, 4u32);
    // SAFETY: `id` has room for the `size` bytes a DWORD takes.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(
                "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management\\PrefetchParameters"
            ),
            w!("BootId"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut id).cast()),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(id)
}

/// Whether a marker was written before Windows last started: then a power cut
/// or a restart ended the engine, and no plugin is to blame. A marker from an
/// engine that did not note it counts as this one.
fn from_another_boot(marker: &str, now: Option<u32>) -> bool {
    let written: Option<u32> = marker
        .lines()
        .find_map(|line| line.strip_prefix(BOOT_PREFIX)?.trim().parse().ok());
    matches!((written, now), (Some(written), Some(now)) if written != now)
}

pub const SUSPENDED_MESSAGE: &str = "yap stopped unexpectedly while plugins were loaded, so plugins are paused and audio runs without them. Resume plugins when you're ready.";

const HANGS: &str = "This plugin isn't responding. yap keeps running, but its controls and other plugins' windows wait for it.";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStatus {
    pub id: String,
    pub loaded: bool,
    pub error: Option<String>,
    pub latency_samples: u32,
    /// The instance crashed and is turned off until it is retried
    /// (`plugins.resume` with its ID). `error` says what happened.
    pub quarantined: bool,
}

/// Per instance: None when its node was installed, otherwise the error.
type InitialOutcome = Arc<Mutex<Vec<(String, Option<String>)>>>;

pub struct PluginManager {
    host: PluginHost,
    /// Loaded instances and what loading reported.
    loaded: HashMap<String, crate::host::LoadedPlugin>,
    errors: HashMap<String, String>,
    /// Instances to load or put into the chain once the plugin thread, which
    /// hangs in one of them, works again.
    waiting: HashSet<String>,
    slots: HashMap<String, usize>,
    /// Instances whose node is installed in the running audio path.
    installed: HashSet<String>,
    suspended: Option<String>,
    folder: Option<PathBuf>,
    verified: HashSet<String>,
    probe: Option<PathBuf>,
    /// What the initial update of a path being opened installed or failed.
    pending_initial: Option<InitialOutcome>,
    /// Instances turned off after a crash, with what happened.
    quarantined: HashMap<String, String>,
    /// What each plugin did the first time it loaded.
    compat: CompatStore,
}

impl PluginManager {
    /// `folder` holds the marker and verification cache (none: in memory only).
    /// `probe` is the engine executable used for the isolated check (none: skip it).
    pub fn new(host: PluginHost, folder: Option<PathBuf>, probe: Option<PathBuf>) -> Self {
        let marker = folder.as_ref().map(|folder| folder.join(MARKER_FILE));
        let marked = marker
            .as_ref()
            .and_then(|marker| std::fs::read_to_string(marker).ok());
        let pc_restarted = marked
            .as_deref()
            .is_some_and(|text| from_another_boot(text, boot_id()));
        if pc_restarted {
            info!("the PC restarted while plugins were loaded; loading them again");
            if let Some(marker) = &marker {
                let _ = std::fs::remove_file(marker);
            }
        }
        let suspended =
            (marker.is_some_and(|marker| marker.exists())).then(|| SUSPENDED_MESSAGE.to_owned());
        if suspended.is_some() {
            warn!("previous engine exited with plugins loaded; plugins are paused");
        }
        let verified = folder
            .as_ref()
            .and_then(|folder| std::fs::read_to_string(folder.join(VERIFIED_FILE)).ok())
            .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
            .unwrap_or_default()
            .into_iter()
            .collect();
        let quarantined = folder
            .as_ref()
            .and_then(|folder| std::fs::read_to_string(folder.join(QUARANTINE_FILE)).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let folder_ref = folder.clone();
        Self {
            host,
            loaded: HashMap::new(),
            errors: HashMap::new(),
            waiting: HashSet::new(),
            slots: HashMap::new(),
            installed: HashSet::new(),
            suspended,
            folder,
            verified,
            probe,
            pending_initial: None,
            compat: CompatStore::open(folder_ref.as_deref()),
            quarantined,
        }
    }

    /// The first-load records, shared with whoever shows editors.
    pub fn compat(&self) -> CompatStore {
        self.compat.clone()
    }

    /// After an unexpected exit, quarantines just the instance the crash site
    /// names (when it is in `chain`) instead of pausing every plugin.
    pub fn recover(&mut self, last: LastCrashSite, chain: &ChainConfig) {
        if self.suspended.is_none() || last.is_empty() {
            return;
        }
        let find = |key: u64| {
            plugins(chain)
                .find(|plugin| key != 0 && crash_key(&plugin.id) == key)
                .map(|plugin| (plugin.id.clone(), plugin.name.clone()))
        };
        let (found, reason) = match (find(last.audio), find(last.plugin)) {
            (Some(found), _) => (
                found,
                "Turned off after it crashed yap while processing audio. The rest of the chain keeps running.",
            ),
            (None, Some(found)) => (
                found,
                "Turned off after it froze or crashed yap while loading or in its controls or editor. The rest of the chain keeps running.",
            ),
            (None, None) => return,
        };
        let (id, name) = found;
        warn!(
            "plugin '{name}' ({id}) was running when the previous engine crashed; it is quarantined and the other plugins resume"
        );
        self.suspended = None;
        self.quarantined.insert(id, reason.to_owned());
        self.save_quarantine();
        self.remove_marker();
    }

    /// Instances whose processing raised an exception since the last call.
    /// They are quarantined: no longer loaded, reported as crashed, and to be
    /// cleared from the running path and released by the caller.
    pub fn take_faults(&mut self) -> Vec<String> {
        let faulted: Vec<(String, u32)> = self
            .loaded
            .iter()
            .filter_map(|(id, loaded)| Some((id.clone(), loaded.fault()?)))
            .collect();
        for (id, code) in &faulted {
            warn!(
                "plugin instance {id} crashed while processing audio ({}); it is quarantined and the rest of the chain keeps running",
                describe_exception(*code)
            );
            self.loaded.remove(id);
            self.quarantined.insert(
                id.clone(),
                format!(
                    "Turned off after it crashed while processing audio ({}). The rest of the chain keeps running.",
                    describe_exception(*code)
                ),
            );
        }
        if !faulted.is_empty() {
            self.save_quarantine();
        }
        faulted.into_iter().map(|(id, _)| id).collect()
    }

    /// Whether any loaded instance's reported latency changed since the last
    /// call or refresh. Cheap enough for every meter tick: one atomic load
    /// per loaded instance.
    pub fn take_latency_changes(&mut self) -> bool {
        let mut changed = false;
        for loaded in self.loaded.values_mut() {
            let current = loaded.current_latency();
            if current != loaded.latency_samples {
                loaded.latency_samples = current;
                changed = true;
            }
        }
        changed
    }

    /// IDs of quarantined instances.
    pub fn quarantined(&self) -> impl Iterator<Item = &str> {
        self.quarantined.keys().map(String::as_str)
    }

    pub fn host(&self) -> PluginHost {
        self.host.clone()
    }

    pub fn suspended(&self) -> Option<&str> {
        self.suspended.as_deref()
    }

    /// Whether plugins wait for one that does not respond.
    pub fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// `true` once when plugins waited and can go into the chain now.
    pub fn take_ready(&mut self) -> bool {
        if self.waiting.is_empty() || self.host.stalled() {
            return false;
        }
        for id in self.waiting.drain() {
            self.errors.remove(&id);
        }
        true
    }

    /// Notes why an instance is not in the chain.
    fn failed(&mut self, id: &str, error: String) {
        if error == STALLED {
            self.waiting.insert(id.to_owned());
        }
        self.errors.insert(id.to_owned(), error);
    }

    pub fn has_loaded(&self) -> bool {
        !self.loaded.is_empty()
    }

    /// Gives every plugin effect without an instance ID a new one.
    pub fn assign_ids(chain: &mut ChainConfig) {
        for plugin in plugins_mut(chain) {
            if plugin.id.is_empty() {
                plugin.id = new_id();
            }
        }
    }

    /// Gives every plugin effect a fresh instance ID, so a loaded preset gets
    /// its own instances with the preset's state.
    pub fn renew_ids(chain: &mut ChainConfig) {
        for plugin in plugins_mut(chain) {
            plugin.id = new_id();
        }
    }

    /// Clients do not send plugin state; keep the engine's copy for instances
    /// that stay in the chain.
    pub fn merge_states(chain: &mut ChainConfig, previous: &ChainConfig) {
        let known: HashMap<&str, &PluginRef> =
            plugins(previous).map(|p| (p.id.as_str(), p)).collect();
        for plugin in plugins_mut(chain) {
            if plugin.state.is_none()
                && plugin.controller_state.is_none()
                && let Some(old) = known.get(plugin.id.as_str())
            {
                plugin.state.clone_from(&old.state);
                plugin.controller_state.clone_from(&old.controller_state);
            }
        }
    }

    /// Whether `previous` has a plugin instance that `next` does not.
    pub fn loses_plugins(previous: &ChainConfig, next: &ChainConfig) -> bool {
        plugins(previous).any(|old| !plugins(next).any(|new| new.id == old.id))
    }

    /// Keeps the plugins that leave the chain, newest last, so that putting
    /// one back (undo) finds its settings.
    pub fn keep_removed(kept: &mut ChainConfig, previous: &ChainConfig, next: &ChainConfig) {
        const KEPT: usize = 8;
        for effect in &previous.effects {
            let Some(old) = &effect.plugin else { continue };
            if plugins(next).any(|new| new.id == old.id) {
                continue;
            }
            kept.effects
                .retain(|e| e.plugin.as_ref().is_none_or(|p| p.id != old.id));
            kept.effects.push(effect.clone());
        }
        let extra = kept.effects.len().saturating_sub(KEPT);
        kept.effects.drain(..extra);
    }

    /// The chain as clients see it: plugin state blobs stay in the engine.
    pub fn strip_states(chain: &ChainConfig) -> ChainConfig {
        let mut chain = chain.clone();
        for plugin in plugins_mut(&mut chain) {
            plugin.state = None;
            plugin.controller_state = None;
        }
        chain
    }

    pub fn statuses(&self, chain: &ChainConfig) -> Vec<PluginStatus> {
        plugins(chain)
            .map(|plugin| PluginStatus {
                id: plugin.id.clone(),
                loaded: self.loaded.contains_key(&plugin.id),
                quarantined: self.quarantined.contains_key(&plugin.id),
                error: self
                    .quarantined
                    .get(&plugin.id)
                    .or_else(|| self.errors.get(&plugin.id))
                    .cloned()
                    .or_else(|| {
                        (self.loaded.contains_key(&plugin.id) && self.host.hangs_in(&plugin.id))
                            .then(|| HANGS.to_owned())
                    })
                    .or_else(|| {
                        self.suspended
                            .as_ref()
                            .filter(|_| !self.loaded.contains_key(&plugin.id))
                            .map(|_| "Paused after an unexpected engine exit".to_owned())
                    }),
                latency_samples: self
                    .loaded
                    .get(&plugin.id)
                    .map_or(0, |loaded| loaded.latency_samples),
            })
            .collect()
    }

    /// Loads every plugin in `chain` that is not loaded yet (after the isolated
    /// check) and returns the IDs of loaded instances no longer in the chain.
    /// Those keep running until [`PluginManager::release`].
    pub async fn sync(&mut self, chain: &ChainConfig) -> Vec<String> {
        let wanted: Vec<PluginRef> = plugins(chain).cloned().collect();
        let ids: HashSet<&str> = wanted.iter().map(|p| p.id.as_str()).collect();
        let removed: Vec<String> = self
            .loaded
            .keys()
            .filter(|id| !ids.contains(id.as_str()))
            .cloned()
            .collect();
        self.errors.retain(|id, _| ids.contains(id.as_str()));
        self.waiting.retain(|id| {
            let kept = ids.contains(id.as_str());
            if !kept && !self.loaded.contains_key(id) {
                // It may still finish loading.
                self.host.unload(id);
            }
            kept
        });
        let quarantined = self.quarantined.len();
        self.quarantined.retain(|id, _| ids.contains(id.as_str()));
        if self.quarantined.len() != quarantined {
            self.save_quarantine();
        }
        if self.suspended.is_some() {
            return removed;
        }
        for plugin in wanted {
            if self.loaded.contains_key(&plugin.id) || self.quarantined.contains_key(&plugin.id) {
                continue;
            }
            let probe = match self.verify(&plugin).await {
                Ok(probe) => probe,
                Err(error) => {
                    warn!(
                        "plugin '{}' failed its isolated check: {error}",
                        plugin.name
                    );
                    self.errors.insert(plugin.id.clone(), error);
                    continue;
                }
            };
            let module = verification_key(Path::new(&plugin.path), &plugin.class_id).ok();
            // Before the call, so a plugin that ends the engine while it loads
            // is found out too.
            self.write_marker();
            let began = Instant::now();
            match self.host.load(plugin.clone()).await {
                Ok(loaded) => {
                    let took = began.elapsed();
                    if let Some(module) = &module {
                        if self.compat.is_new(&plugin, module) {
                            info!(
                                "plugin '{}' first loaded in {} ms ({})",
                                plugin.name,
                                took.as_millis(),
                                loaded.layout.describe()
                            );
                        }
                        self.compat
                            .loaded(&plugin, module, took, probe, loaded.layout);
                    }
                    self.errors.remove(&plugin.id);
                    self.waiting.remove(&plugin.id);
                    self.loaded.insert(plugin.id.clone(), loaded);
                }
                Err(error) => {
                    warn!("plugin '{}' could not load: {error}", plugin.name);
                    self.failed(&plugin.id, error);
                }
            }
        }
        if self.loaded.is_empty() && self.waiting.is_empty() {
            self.remove_marker();
        }
        // Slots for loaded instances in the chain, reusing freed ones.
        for plugin in plugins(chain) {
            if self.loaded.contains_key(&plugin.id) && !self.slots.contains_key(&plugin.id) {
                // Slots of removed instances are freed only after their nodes
                // have been cleared, so the two never share a slot.
                let used: HashSet<usize> = self.slots.values().copied().collect();
                match (0..MAX_EFFECTS).find(|slot| !used.contains(slot)) {
                    Some(free) => {
                        self.slots.insert(plugin.id.clone(), free);
                    }
                    None => {
                        self.errors.insert(
                            plugin.id.clone(),
                            "No free plugin slot; remove an effect and try again".into(),
                        );
                    }
                }
            }
        }
        removed
    }

    /// Builds the update that brings a running path at `rate` in line with
    /// `chain`: nodes for newly loaded instances, cleared slots for removed ones.
    pub async fn update(
        &mut self,
        chain: &ChainConfig,
        rate: u32,
        removed: &[String],
    ) -> Result<ChainUpdate, String> {
        let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
        for id in removed {
            if self.installed.remove(id)
                && let Some(&slot) = self.slots.get(id)
            {
                slots[slot] = SlotChange::Clear;
            }
        }
        for plugin in plugins(chain) {
            let Some(&slot) = self.slots.get(&plugin.id) else {
                continue;
            };
            if self.installed.contains(&plugin.id) || !self.loaded.contains_key(&plugin.id) {
                continue;
            }
            match self.host.node(&plugin.id, rate).await {
                Ok(node) => {
                    slots[slot] = SlotChange::Set(node);
                    self.installed.insert(plugin.id.clone());
                    self.refresh_latency(plugin, rate).await;
                }
                Err(error) => self.failed(&plugin.id, error),
            }
        }
        let prepared = chain.prepare_with(rate, |plugin| {
            self.installed
                .contains(&plugin.id)
                .then(|| self.slots.get(&plugin.id).copied())
                .flatten()
        })?;
        Ok(ChainUpdate {
            chain: prepared,
            slots,
        })
    }

    /// The first update for an audio path being opened, built on the blocking
    /// thread that opens it once the sample rate is known.
    pub fn initial(
        &mut self,
        chain: &ChainConfig,
    ) -> impl FnOnce(u32) -> Result<ChainUpdate, String> + Send + 'static {
        self.installed.clear();
        let host = self.host.clone();
        let chain = chain.clone();
        let wanted: Vec<(String, usize)> = plugins(&chain)
            .filter(|plugin| self.loaded.contains_key(&plugin.id))
            .filter_map(|plugin| Some((plugin.id.clone(), *self.slots.get(&plugin.id)?)))
            .collect();
        let outcome = Arc::new(Mutex::new(Vec::new()));
        self.pending_initial = Some(Arc::clone(&outcome));
        move |rate| {
            let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
            let mut installed = HashMap::new();
            for (id, slot) in wanted {
                let result = host.node_blocking(&id, rate);
                match result {
                    Ok(node) => {
                        slots[slot] = SlotChange::Set(node);
                        installed.insert(id.clone(), slot);
                        outcome.lock().unwrap().push((id, None));
                    }
                    Err(error) => outcome.lock().unwrap().push((id, Some(error))),
                }
            }
            let prepared = chain.prepare_with(rate, |plugin| installed.get(&plugin.id).copied())?;
            Ok(ChainUpdate {
                chain: prepared,
                slots,
            })
        }
    }

    /// Records what the initial update installed once the path has started.
    pub async fn started(&mut self, chain: &ChainConfig, rate: u32) {
        if let Some(outcome) = self.pending_initial.take() {
            let outcome: Vec<_> = outcome.lock().unwrap().drain(..).collect();
            for (id, error) in outcome {
                match error {
                    None => {
                        self.installed.insert(id);
                    }
                    Some(error) => self.failed(&id, error),
                }
            }
        }
        let installed: Vec<PluginRef> = plugins(chain)
            .filter(|plugin| self.installed.contains(&plugin.id))
            .cloned()
            .collect();
        for plugin in &installed {
            self.refresh_latency(plugin, rate).await;
        }
    }

    /// Plugins report latency only once processing is set up, so the value
    /// from loading is replaced after the instance's node is prepared. Loading
    /// an instance that exists only reads its current values.
    async fn refresh_latency(&mut self, plugin: &PluginRef, rate: u32) {
        if self.loaded.contains_key(&plugin.id)
            && let Ok(current) = self.host.load(plugin.clone()).await
            && let Some(loaded) = self.loaded.get_mut(&plugin.id)
        {
            loaded.latency_samples = current.latency_samples;
            self.compat
                .latency(&plugin.id, current.latency_samples, rate);
        }
    }

    /// Sum of the reported latencies of the loaded plugins in `chain` that
    /// audio passes through, in samples at the running rate. A plugin that is
    /// switched off, or a bypassed chain, is skipped by the DSP and adds no
    /// delay. yap does not compensate it.
    pub fn chain_latency_samples(&self, chain: &ChainConfig) -> u32 {
        if chain.bypassed {
            return 0;
        }
        chain
            .effects
            .iter()
            .filter(|effect| effect.enabled && effect.kind == EffectKind::Plugin)
            .filter_map(|effect| effect.plugin.as_ref())
            .filter_map(|plugin| self.loaded.get(&plugin.id))
            .map(|loaded| loaded.latency_samples)
            .sum()
    }

    /// The latency instance `id` reports, in samples at the running rate,
    /// while it is loaded.
    pub fn latency_samples(&self, id: &str) -> Option<u32> {
        self.loaded.get(id).map(|loaded| loaded.latency_samples)
    }

    /// The running path stopped; its nodes are gone.
    pub fn stopped(&mut self) {
        self.installed.clear();
        self.pending_initial = None;
    }

    /// Releases instances that left the chain. The host waits until the audio
    /// path has returned their nodes.
    pub fn release(&mut self, removed: Vec<String>) {
        for id in removed {
            self.loaded.remove(&id);
            self.slots.remove(&id);
            self.installed.remove(&id);
            self.host.unload(&id);
        }
        if self.loaded.is_empty() && self.waiting.is_empty() {
            self.remove_marker();
        }
    }

    /// Copies each loaded instance's current state into `chain`.
    pub async fn refresh_states(&self, chain: &mut ChainConfig) {
        if self.loaded.is_empty() {
            return;
        }
        let states = self.host.states().await;
        for plugin in plugins_mut(chain) {
            if let Some((state, controller)) = states.get(&plugin.id) {
                plugin.state.clone_from(state);
                plugin.controller_state.clone_from(controller);
            }
        }
    }

    /// Resumes paused plugins and retries quarantined instances: all of them,
    /// or only instance `id`. Returns `false` when there was nothing to do.
    pub fn resume(&mut self, id: Option<&str>) -> bool {
        if let Some(id) = id {
            let retried = self.quarantined.remove(id).is_some();
            if retried {
                info!("retrying quarantined plugin instance {id}");
                self.errors.remove(id);
                self.save_quarantine();
            }
            return retried;
        }
        let mut changed = false;
        if self.suspended.take().is_some() {
            info!("plugins resumed");
            self.errors.clear();
            self.remove_marker();
            changed = true;
        }
        if !self.quarantined.is_empty() {
            info!(
                "retrying {} quarantined plugin instance(s)",
                self.quarantined.len()
            );
            self.quarantined.clear();
            self.save_quarantine();
            changed = true;
        }
        changed
    }

    /// Releases everything after audio has stopped; a clean exit.
    pub async fn shutdown(&mut self) {
        self.installed.clear();
        self.loaded.clear();
        self.slots.clear();
        self.waiting.clear();
        // While a plugin hangs the marker stays, so the next start leaves that
        // plugin out instead of hanging in it again.
        if self.host.shutdown().await && self.suspended.is_none() {
            self.remove_marker();
        }
    }

    fn write_marker(&self) {
        if let Some(folder) = &self.folder {
            let _ = std::fs::create_dir_all(folder);
            let boot = boot_id().map_or_else(String::new, |id| format!("{BOOT_PREFIX}{id}\n"));
            let _ = std::fs::write(folder.join(MARKER_FILE), format!("plugins loaded\n{boot}"));
        }
    }

    fn remove_marker(&self) {
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_file(folder.join(MARKER_FILE));
        }
    }

    fn save_quarantine(&self) {
        let Some(folder) = &self.folder else {
            return;
        };
        let path = folder.join(QUARANTINE_FILE);
        if self.quarantined.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            let _ = std::fs::create_dir_all(folder);
            let _ = std::fs::write(
                path,
                serde_json::to_string_pretty(&self.quarantined).unwrap_or_default(),
            );
        }
    }

    /// Runs the plugin in a disposable child first. Results are cached per
    /// module file, so a plugin is checked again after it is updated. Returns
    /// how long the check took, when it ran.
    async fn verify(&mut self, plugin: &PluginRef) -> Result<Option<Duration>, String> {
        let Some(probe) = self.probe.clone() else {
            return Ok(None);
        };
        let key = verification_key(Path::new(&plugin.path), &plugin.class_id)?;
        if self.verified.contains(&key) {
            return Ok(None);
        }
        let (path, class) = (plugin.path.clone(), plugin.class_id.clone());
        let began = Instant::now();
        tokio::task::spawn_blocking(move || run_probe(&probe, &path, &class))
            .await
            .map_err(|e| e.to_string())??;
        let took = began.elapsed();
        self.verified.insert(key);
        if let Some(folder) = &self.folder {
            let list: Vec<&String> = self.verified.iter().collect();
            let _ = std::fs::create_dir_all(folder);
            let _ = std::fs::write(
                folder.join(VERIFIED_FILE),
                serde_json::to_string(&list).unwrap_or_default(),
            );
        }
        Ok(Some(took))
    }
}

/// Module file identity: path, class, size and modification time.
fn verification_key(path: &Path, class: &str) -> Result<String, String> {
    let binary = crate::plugins::binary(path)?;
    let meta = std::fs::metadata(&binary).map_err(|e| e.to_string())?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs());
    Ok(format!(
        "{}|{}|{}|{}",
        binary.display(),
        class.to_ascii_uppercase(),
        meta.len(),
        modified
    ))
}

fn run_probe(engine: &Path, path: &str, class: &str) -> Result<(), String> {
    let mut child = Command::new(engine)
        .args(["--probe-vst3", path, "--class", class])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start the plugin check: {e}"))?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                let mut detail = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    use std::io::Read;
                    let _ = stderr.read_to_string(&mut detail);
                }
                let detail = detail.trim();
                return Err(if detail.is_empty() {
                    format!("The plugin failed its safety check ({status})")
                } else {
                    format!("The plugin failed its safety check: {detail}")
                });
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The plugin did not finish its safety check in time".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn plugins(chain: &ChainConfig) -> impl Iterator<Item = &PluginRef> {
    chain
        .effects
        .iter()
        .filter(|effect| effect.kind == EffectKind::Plugin)
        .filter_map(|effect| effect.plugin.as_ref())
}

fn plugins_mut(chain: &mut ChainConfig) -> impl Iterator<Item = &mut PluginRef> {
    chain
        .effects
        .iter_mut()
        .filter(|effect| effect.kind == EffectKind::Plugin)
        .filter_map(|effect| effect.plugin.as_mut())
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "p{:x}{:04x}",
        nanos & 0xffff_ffff_ffff,
        COUNTER.fetch_add(1, Ordering::Relaxed) & 0xffff
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use micchain_core::chain::EffectConfig;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn chain_with(ids: &[&str]) -> ChainConfig {
        ChainConfig {
            bypassed: false,
            effects: ids
                .iter()
                .map(|id| EffectConfig {
                    kind: EffectKind::Plugin,
                    plugin: Some(PluginRef {
                        id: (*id).into(),
                        path: "C:/x.vst3".into(),
                        class_id: "0123456789ABCDEF0123456789ABCDEF".into(),
                        state: Some(format!("state-{id}")),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .collect(),
        }
    }

    #[test]
    fn a_restart_of_the_pc_is_not_a_plugin_crash() {
        assert!(from_another_boot("plugins loaded\nboot 7\n", Some(8)));
        assert!(!from_another_boot("plugins loaded\nboot 8\n", Some(8)));
        // Not known: treat it as a crash, as before.
        assert!(!from_another_boot("plugins loaded\n", Some(8)));
        assert!(!from_another_boot("plugins loaded\nboot 7\n", None));
        assert!(boot_id().is_some());
    }

    #[test]
    fn ids_are_assigned_once_and_unique() {
        let mut chain = chain_with(&["", "", "kept"]);
        PluginManager::assign_ids(&mut chain);
        let ids: Vec<_> = plugins(&chain).map(|p| p.id.clone()).collect();
        assert_eq!(ids[2], "kept");
        assert!(!ids[0].is_empty() && ids[0] != ids[1]);
        assert!(chain.validate().is_ok());
    }

    #[test]
    fn client_chains_keep_engine_side_state() {
        let previous = chain_with(&["a", "b"]);
        let stripped = PluginManager::strip_states(&previous);
        assert!(plugins(&stripped).all(|p| p.state.is_none()));
        let mut edited = chain_with(&["b", "c"]);
        for plugin in plugins_mut(&mut edited) {
            plugin.state = None;
        }
        PluginManager::merge_states(&mut edited, &previous);
        let states: Vec<_> = plugins(&edited).map(|p| p.state.clone()).collect();
        assert_eq!(states, [Some("state-b".to_owned()), None]);
    }

    #[test]
    fn a_plugin_put_back_finds_its_settings() {
        let (before, after) = (chain_with(&["a", "b"]), chain_with(&["b"]));
        assert!(PluginManager::loses_plugins(&before, &after));
        assert!(!PluginManager::loses_plugins(&after, &before));
        let mut kept = ChainConfig::default();
        PluginManager::keep_removed(&mut kept, &before, &after);
        let mut undone = PluginManager::strip_states(&before);
        PluginManager::merge_states(&mut undone, &after);
        PluginManager::merge_states(&mut undone, &kept);
        let states: Vec<_> = plugins(&undone).map(|p| p.state.clone().unwrap()).collect();
        assert_eq!(states, ["state-a", "state-b"]);
        for id in 0..20 {
            PluginManager::keep_removed(&mut kept, &chain_with(&[&id.to_string()]), &after);
        }
        assert_eq!(kept.effects.len(), 8);
    }

    fn manager_after_crash(name: &str) -> (PluginManager, PathBuf) {
        let folder =
            std::env::temp_dir().join(format!("yap-recover-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(MARKER_FILE),
            b"plugins loaded
",
        )
        .unwrap();
        let (events, _) = tokio::sync::broadcast::channel(4);
        let host = PluginHost::start(events).unwrap();
        (PluginManager::new(host, Some(folder.clone()), None), folder)
    }

    #[test]
    fn a_latency_change_while_running_reaches_the_chain_total() {
        let chain = chain_with(&["a", "b"]);
        let (events, _) = tokio::sync::broadcast::channel(4);
        let mut manager = PluginManager::new(PluginHost::start(events).unwrap(), None, None);
        let mut latencies = Vec::new();
        for (id, samples) in [("a", 64), ("b", 0)] {
            let latency = Arc::new(AtomicU32::new(samples));
            latencies.push(Arc::clone(&latency));
            manager.loaded.insert(
                id.into(),
                crate::host::LoadedPlugin {
                    id: id.into(),
                    latency_samples: samples,
                    parameter_count: 0,
                    has_controller: false,
                    layout: crate::plugin_probe::MainLayout::STEREO,
                    fault: Arc::default(),
                    latency,
                },
            );
        }
        assert!(!manager.take_latency_changes(), "nothing changed yet");
        assert_eq!(manager.chain_latency_samples(&chain), 64);

        // "b" turned on a 10 ms lookahead at 48 kHz.
        latencies[1].store(480, Ordering::Release);
        assert!(manager.take_latency_changes());
        assert_eq!(manager.chain_latency_samples(&chain), 544);
        assert_eq!(manager.statuses(&chain)[1].latency_samples, 480);
        assert!(!manager.take_latency_changes(), "reported once");

        // Off plugins and a bypassed chain are skipped by the DSP, so they add
        // no delay; each plugin still reports its own figure.
        let mut off = chain.clone();
        off.effects[1].enabled = false;
        assert_eq!(manager.chain_latency_samples(&off), 64);
        assert_eq!(manager.statuses(&off)[1].latency_samples, 480);
        let mut bypassed = chain.clone();
        bypassed.bypassed = true;
        assert_eq!(manager.chain_latency_samples(&bypassed), 0);
    }

    #[test]
    fn a_crash_site_quarantines_only_the_instance_it_names() {
        let chain = chain_with(&["a", "b"]);
        let (mut manager, folder) = manager_after_crash("named");
        assert!(manager.suspended().is_some(), "an unexpected exit was seen");
        manager.recover(
            LastCrashSite {
                audio: 0,
                plugin: crash_key("b"),
            },
            &chain,
        );
        assert!(manager.suspended().is_none(), "the other plugins resume");
        assert_eq!(manager.quarantined().collect::<Vec<_>>(), ["b"]);
        let statuses = manager.statuses(&chain);
        assert!(!statuses[0].quarantined && statuses[0].error.is_none());
        assert!(statuses[1].quarantined);
        assert!(folder.join(QUARANTINE_FILE).exists());
        assert!(!folder.join(MARKER_FILE).exists());
        // Persisted until retried.
        let (events, _) = tokio::sync::broadcast::channel(4);
        let mut again = PluginManager::new(
            PluginHost::start(events).unwrap(),
            Some(folder.clone()),
            None,
        );
        assert_eq!(again.quarantined().collect::<Vec<_>>(), ["b"]);
        assert!(!again.resume(Some("a")), "nothing to retry");
        assert!(again.resume(Some("b")));
        assert!(!folder.join(QUARANTINE_FILE).exists());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn without_a_matching_crash_site_every_plugin_stays_paused() {
        let chain = chain_with(&["a", "b"]);
        let (mut manager, folder) = manager_after_crash("unnamed");
        manager.recover(LastCrashSite::default(), &chain);
        assert!(manager.suspended().is_some());
        manager.recover(
            LastCrashSite {
                audio: crash_key("not in the chain"),
                plugin: 0,
            },
            &chain,
        );
        assert!(manager.suspended().is_some());
        assert_eq!(manager.quarantined().count(), 0);
        assert!(manager.statuses(&chain).iter().all(|s| s.error.is_some()));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
