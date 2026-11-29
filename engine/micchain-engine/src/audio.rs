//! Audio controller: owns the live microphone path and keeps it in the state
//! the settings ask for.
//!
//! This is control-plane code. It decides when streams are opened and closed
//! and reports what they are doing; it never touches samples. One task owns
//! all the state, so every change is serialized through its command queue.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::host::{CrashSite, PluginHost};
use crate::meters::{MeterDescriptor, MeterMemory};
use crate::plugin_chain::{PluginManager, PluginStatus};
use crate::presets::PresetStore;
use micchain_core::chain::ChainConfig;
use micchain_core::chain::ChainUpdate;
use micchain_core::devices::{AudioDevice, DataFlow, DeviceService};
use micchain_core::dsp::db_to_gain;
use micchain_core::passthrough::{AudioError, Passthrough, PassthroughConfig, PassthroughInfo};
use serde::Serialize;
use serde_json::json;
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::time::{Instant, MissedTickBehavior};

use crate::protocol::{Outgoing, event};
use crate::settings::{self, AudioSettings, AudioSettingsPatch, PatchEffect};
use crate::{info, warn};

mod lifecycle;
use lifecycle::{
    DefaultEndpoints, Lifecycle, MainAction, MainStreams, MonitorAction, MonitorStream,
    RETRY_INTERVAL, main_action,
};

/// How often levels and counters are pushed to clients while audio runs.
const METER_INTERVAL: Duration = Duration::from_millis(50);

/// Windows reports one device change as a burst of notifications.
const DEVICE_CHANGE_SETTLE: Duration = Duration::from_millis(300);

/// Plugin state edited in an editor is saved at most this often.
const PLUGIN_SAVE_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioStatus {
    /// Not enabled.
    Stopped,
    /// Enabled and streaming.
    Running,
    /// Enabled but the streams cannot be opened right now; retrying.
    Recovering,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioState {
    pub status: AudioStatus,
    /// Why the path is not running, when `status` is `recovering`.
    pub error: Option<String>,
    pub settings: AudioSettings,
    /// How the endpoints were opened, when `status` is `running`.
    pub streams: Option<PassthroughInfo>,
    pub monitor_error: Option<String>,
    /// One entry per plugin effect in the chain.
    pub plugins: Vec<PluginStatus>,
    /// Why plugins are paused, when they are.
    pub plugins_suspended: Option<String>,
    /// Sum of the latencies the loaded plugins report, in samples at the
    /// running rate. Not compensated; reported once processing is set up.
    pub plugin_latency_samples: u32,
}

enum Command {
    SetChain(ChainConfig, oneshot::Sender<Result<AudioState, String>>),
    Preset(
        PresetCommand,
        oneshot::Sender<Result<serde_json::Value, String>>,
    ),
    GetState(oneshot::Sender<AudioState>),
    Configure(
        AudioSettingsPatch,
        oneshot::Sender<Result<AudioState, String>>,
    ),
    SetEnabled(bool, oneshot::Sender<AudioState>),
    /// Resume paused plugins and retry quarantined ones, or retry one instance.
    ResumePlugins(Option<String>, oneshot::Sender<AudioState>),
    Shutdown(oneshot::Sender<()>),
}

#[derive(Debug)]
pub enum PresetCommand {
    List,
    Save(String),
    Load(String),
    Export(String),
    Import(String),
}

/// Cloneable handle to the controller task.
#[derive(Clone)]
pub struct AudioHandle {
    commands: mpsc::Sender<Command>,
    enabled: watch::Receiver<bool>,
    meters: MeterDescriptor,
    plugins: PluginHost,
}

impl AudioHandle {
    pub fn meters(&self) -> MeterDescriptor {
        self.meters.clone()
    }
    /// The plugin host, for editor and parameter requests.
    pub fn plugins(&self) -> PluginHost {
        self.plugins.clone()
    }
    /// Resumes paused plugins and retries every quarantined instance, or
    /// retries only instance `id`.
    pub async fn resume_plugins(&self, id: Option<String>) -> Option<AudioState> {
        self.ask(|reply| Command::ResumePlugins(id, reply)).await
    }
    pub async fn set_chain(&self, chain: ChainConfig) -> Option<Result<AudioState, String>> {
        self.ask(|reply| Command::SetChain(chain, reply)).await
    }
    pub async fn preset(
        &self,
        command: PresetCommand,
    ) -> Option<Result<serde_json::Value, String>> {
        self.ask(|reply| Command::Preset(command, reply)).await
    }
    pub async fn state(&self) -> Option<AudioState> {
        self.ask(Command::GetState).await
    }

    pub async fn configure(&self, patch: AudioSettingsPatch) -> Option<Result<AudioState, String>> {
        self.ask(|reply| Command::Configure(patch, reply)).await
    }

    pub async fn set_enabled(&self, enabled: bool) -> Option<AudioState> {
        self.ask(|reply| Command::SetEnabled(enabled, reply)).await
    }

    /// Stops the streams and ends the controller task.
    pub async fn shutdown(&self) {
        let _ = self.ask(Command::Shutdown).await;
    }

    /// Whether the microphone path is meant to be running. While it is, the
    /// engine has work to do even with no client connected.
    pub fn enabled(&self) -> watch::Receiver<bool> {
        self.enabled.clone()
    }

    /// `None` means the controller has shut down.
    async fn ask<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> Option<T> {
        let (reply, response) = oneshot::channel();
        self.commands.send(command(reply)).await.ok()?;
        response.await.ok()
    }
}

pub struct AudioControllerConfig {
    pub meters: MeterMemory,
    pub devices: Arc<DeviceService>,
    /// Signalled whenever Windows reports an audio device change.
    pub device_changes: Arc<Notify>,
    /// Pre-serialized event lines for every connected client.
    pub events: broadcast::Sender<Arc<str>>,
    /// Where settings are kept, or `None` to keep them in memory only.
    pub settings_path: Option<PathBuf>,
    /// Engine executable used to check plugins in a disposable process before
    /// loading them, or `None` to skip the check (tests).
    pub plugin_probe: Option<PathBuf>,
}

/// Loads settings and starts the controller task. Must be called from inside
/// a Tokio runtime.
pub fn spawn(config: AudioControllerConfig) -> std::io::Result<AudioHandle> {
    let settings = match &config.settings_path {
        Some(path) => {
            let (settings, problem) = settings::load(path);
            if let Some(problem) = problem {
                warn!(
                    "ignoring settings in {}: {problem}; using defaults",
                    path.display()
                );
            }
            settings
        }
        None => AudioSettings::default(),
    };

    let (commands, inbox) = mpsc::channel(16);
    let (failures, failure_inbox) = mpsc::unbounded_channel();
    let (enabled_tx, enabled) = watch::channel(settings.enabled);
    let descriptor = config.meters.descriptor();
    let presets = PresetStore::open(
        config
            .settings_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.join("presets")),
    );
    let folder = config
        .settings_path
        .as_ref()
        .and_then(|p| p.parent())
        .map(PathBuf::from);
    // Read where the previous engine was before this one overwrites it.
    let (crash_site, last_crash) = CrashSite::open(folder.as_deref());
    let host = PluginHost::start_with(config.events.clone(), crash_site)?;
    let mut plugins = PluginManager::new(host.clone(), folder, config.plugin_probe);
    plugins.recover(last_crash, &settings.chain);
    let controller = Controller {
        plugins,
        last_plugin_save: Instant::now(),
        meters: config.meters,
        presets,
        settings,
        settings_path: config.settings_path,
        devices: config.devices,
        events: config.events,
        running: None,
        lifecycle: Lifecycle::default(),
        defaults: None,
        defaults_retry_at: None,
        failures,
        enabled_tx,
        plugin_state_dirty: false,
    };
    tokio::spawn(controller.run(inbox, failure_inbox, config.device_changes));
    Ok(AudioHandle {
        commands,
        enabled,
        meters: descriptor,
        plugins: host,
    })
}

struct Controller {
    plugins: PluginManager,
    last_plugin_save: Instant,
    meters: MeterMemory,
    presets: PresetStore,
    settings: AudioSettings,
    settings_path: Option<PathBuf>,
    devices: Arc<DeviceService>,
    events: broadcast::Sender<Arc<str>>,
    running: Option<Passthrough>,
    lifecycle: Lifecycle,
    defaults: Option<DefaultEndpoints>,
    defaults_retry_at: Option<Instant>,
    failures: mpsc::UnboundedSender<(u64, AudioError)>,
    enabled_tx: watch::Sender<bool>,
    plugin_state_dirty: bool,
}

impl Controller {
    async fn run(
        mut self,
        mut inbox: mpsc::Receiver<Command>,
        mut failures: mpsc::UnboundedReceiver<(u64, AudioError)>,
        device_changes: Arc<Notify>,
    ) {
        let mut meters = tokio::time::interval(METER_INTERVAL);
        meters.set_missed_tick_behavior(MissedTickBehavior::Skip);

        // Bring the path up if it was enabled when the engine last ran.
        if self.settings.enabled {
            self.reconcile().await;
        } else {
            let removed = self.plugins.sync(&self.settings.chain).await;
            self.plugins.release(removed);
        }

        loop {
            let retry_at = self.lifecycle.retry_at;
            tokio::select! {
                command = inbox.recv() => match command {
                    Some(Command::SetChain(chain, reply)) => {
                        let result = self.set_chain(chain).await;
                        let _ = reply.send(result);
                    }
                    Some(Command::Preset(command, reply)) => {
                        let result = self.preset(command).await;
                        let _ = reply.send(result);
                    }
                    Some(Command::ResumePlugins(id, reply)) => {
                        self.resume_plugins(id).await;
                        let _ = reply.send(self.state());
                    }
                    Some(Command::GetState(reply)) => {
                        let _ = reply.send(self.state());
                    }
                    Some(Command::Configure(patch, reply)) => {
                        let _ = reply.send(self.configure(patch).await);
                    }
                    Some(Command::SetEnabled(enabled, reply)) => {
                        self.set_enabled(enabled).await;
                        let _ = reply.send(self.state());
                    }
                    Some(Command::Shutdown(reply)) => {
                        self.shut_down().await;
                        let _ = reply.send(());
                        return;
                    }
                    None => {
                        self.shut_down().await;
                        return;
                    }
                },
                Some((generation, error)) = failures.recv() => {
                    if self.lifecycle.accepts_failure(generation) {
                        warn!("audio stopped: {error}");
                        self.stop().await;
                        // Usually a device was unplugged; the device-change
                        // notification that follows triggers the real retry.
                        self.lifecycle.failed(error.to_string(), Instant::now());
                        self.publish_state();
                    }
                }
                () = device_changes.notified() => {
                    // Let the burst settle, then check whether the devices we
                    // should be using are still the ones we are using.
                    loop {
                        tokio::select! {
                            () = device_changes.notified() => {}
                            () = tokio::time::sleep(DEVICE_CHANGE_SETTLE) => break,
                        }
                    }
                    self.invalidate_defaults();
                    if self.settings.enabled {
                        self.lifecycle.devices_changed();
                        self.reconcile().await;
                    }
                }
                () = async { tokio::time::sleep_until(retry_at.unwrap()).await }, if retry_at.is_some() => {
                    if self.lifecycle.retry_due(self.settings.enabled, Instant::now()) {
                        self.reconcile().await;
                    }
                }
                _ = meters.tick() => {
                    let faulted = self.plugins.take_faults();
                    if !faulted.is_empty() {
                        self.contain(faulted).await;
                    }
                    if self.plugins.host().take_dirty() {
                        self.plugin_state_dirty = true;
                    }
                    if self.plugin_state_dirty && self.last_plugin_save.elapsed() >= PLUGIN_SAVE_INTERVAL {
                        self.plugin_state_dirty = false;
                        self.last_plugin_save = Instant::now();
                        let mut chain = self.settings.chain.clone();
                        self.plugins.refresh_states(&mut chain).await;
                        self.settings.chain = chain;
                        self.save_settings();
                    }
                    let Some(running) = &mut self.running else { continue };
                    running.drop_retired();
                    self.meters.publish(Some(&running.stats()));
                    let before = self.lifecycle.monitor_error.clone();
                    self.reconcile_monitor().await;
                    if before != self.lifecycle.monitor_error { self.publish_state(); }
                }
            }
        }
    }

    async fn set_chain(&mut self, mut chain: ChainConfig) -> Result<AudioState, String> {
        chain.validate()?;
        PluginManager::assign_ids(&mut chain);
        PluginManager::merge_states(&mut chain, &self.settings.chain);
        chain.validate()?;
        let removed = self.plugins.sync(&chain).await;
        if let Some(running) = &self.running {
            let rate = running.info().sample_rate;
            let update = self.plugins.update(&chain, rate, &removed).await?;
            if !self.push_update(update).await {
                // The audio thread is not taking updates; reopen the path.
                self.stop().await;
                self.plugins.release(removed);
                self.settings.chain = chain;
                self.reconcile_quietly().await;
                self.save_settings();
                self.publish_state();
                return Ok(self.state());
            }
        }
        self.plugins.release(removed);
        self.plugins.refresh_states(&mut chain).await;
        self.settings.chain = chain;
        self.save_settings();
        self.publish_state();
        Ok(self.state())
    }

    /// Hands `update` to the running path, waiting for a running crossfade to
    /// finish. `false` when the audio thread is not taking updates.
    async fn push_update(&mut self, mut update: ChainUpdate) -> bool {
        let Some(running) = &mut self.running else {
            return true;
        };
        // The audio thread takes one update per 5 ms crossfade.
        for _ in 0..=200 {
            match running.update_chain(update) {
                Ok(()) => return true,
                Err(returned) => {
                    update = returned;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        }
        false
    }

    /// Takes instances that crashed out of the running path and releases
    /// them; every other effect keeps processing. Their nodes already pass
    /// audio through, so this only tidies up and reports the quarantine.
    async fn contain(&mut self, faulted: Vec<String>) {
        if let Some(running) = &self.running {
            let rate = running.info().sample_rate;
            match self
                .plugins
                .update(&self.settings.chain, rate, &faulted)
                .await
            {
                Ok(update) => {
                    if !self.push_update(update).await {
                        self.stop().await;
                        self.plugins.release(faulted);
                        self.reconcile_quietly().await;
                        self.publish_state();
                        return;
                    }
                }
                Err(error) => warn!("could not remove a crashed plugin from the chain: {error}"),
            }
        }
        self.plugins.release(faulted);
        self.publish_state();
    }

    async fn resume_plugins(&mut self, id: Option<String>) {
        let was_suspended = self.plugins.suspended().is_some();
        if !self.plugins.resume(id.as_deref()) {
            return;
        }
        if !was_suspended {
            // Only quarantined instances: load fresh ones into the running
            // chain like any other edit, without interrupting the others.
            if let Err(error) = self.set_chain(self.settings.chain.clone()).await {
                warn!("could not retry plugins: {error}");
            }
            return;
        }
        if self.running.is_some() {
            // Reopen so the plugins are active from the first sample.
            self.stop().await;
            self.reconcile_quietly().await;
        } else {
            let removed = self.plugins.sync(&self.settings.chain).await;
            self.plugins.release(removed);
        }
        self.publish_state();
    }

    /// Stops audio, saves plugin state and releases plugins: a clean exit.
    async fn shut_down(&mut self) {
        self.stop().await;
        let mut chain = self.settings.chain.clone();
        self.plugins.refresh_states(&mut chain).await;
        self.settings.chain = chain;
        self.save_settings();
        self.plugins.shutdown().await;
    }

    async fn preset(&mut self, command: PresetCommand) -> Result<serde_json::Value, String> {
        match command {
            PresetCommand::List => Ok(json!({ "names": self.presets.list() })),
            PresetCommand::Save(name) => {
                let mut chain = self.settings.chain.clone();
                self.plugins.refresh_states(&mut chain).await;
                self.presets.save(name, chain)?;
                Ok(json!({ "names": self.presets.list() }))
            }
            PresetCommand::Load(name) => {
                let mut chain = crate::presets::parse(&self.presets.export(&name)?)?.chain;
                // Fresh instances, created from the preset's own plugin state.
                PluginManager::renew_ids(&mut chain);
                Ok(json!(self.set_chain(chain).await?))
            }
            PresetCommand::Export(name) => Ok(json!({ "json": self.presets.export(&name)? })),
            PresetCommand::Import(text) => {
                self.presets.import(text)?;
                Ok(json!({ "names": self.presets.list() }))
            }
        }
    }

    fn state(&self) -> AudioState {
        let mut settings = self.settings.clone();
        settings.chain = PluginManager::strip_states(&self.settings.chain);
        AudioState {
            plugins: self.plugins.statuses(&self.settings.chain),
            plugins_suspended: self.plugins.suspended().map(str::to_owned),
            plugin_latency_samples: self.plugins.chain_latency_samples(&self.settings.chain),
            status: match (&self.running, self.settings.enabled) {
                (Some(_), _) => AudioStatus::Running,
                (None, true) => AudioStatus::Recovering,
                (None, false) => AudioStatus::Stopped,
            },
            error: self.lifecycle.error.clone(),
            monitor_error: self.lifecycle.monitor_error.clone(),
            settings,
            streams: self.running.as_ref().map(|running| running.info().clone()),
        }
    }

    fn publish_state(&self) {
        let _ = self.enabled_tx.send_if_modified(|enabled| {
            let changed = *enabled != self.settings.enabled;
            *enabled = self.settings.enabled;
            changed
        });
        let line = Outgoing::event(event::AUDIO_STATE, json!(self.state())).to_line();
        let _ = self.events.send(line.into());
    }

    fn save_settings(&self) {
        if let Some(path) = &self.settings_path
            && let Err(error) = settings::save(path, &self.settings)
        {
            warn!("could not save settings to {}: {error}", path.display());
        }
    }

    async fn configure(&mut self, patch: AudioSettingsPatch) -> Result<AudioState, String> {
        match self.settings.apply(patch)? {
            PatchEffect::Nothing => return Ok(self.state()),
            PatchEffect::Levels | PatchEffect::Monitoring => {
                if let Some(running) = &self.running {
                    running.set_gain(db_to_gain(self.settings.gain_db));
                    running.set_muted(self.settings.muted);
                    running.set_monitor_gain(db_to_gain(self.settings.gain_db));
                }
                self.lifecycle.clear_monitor_error();
                self.reconcile_monitor().await;
            }
            PatchEffect::Streams => {
                if self.settings.enabled {
                    self.stop().await;
                    self.reconcile_quietly().await;
                }
            }
        }
        self.save_settings();
        self.publish_state();
        Ok(self.state())
    }

    async fn set_enabled(&mut self, enabled: bool) {
        if self.settings.enabled == enabled {
            return;
        }
        self.settings.enabled = enabled;
        info!("audio {}", if enabled { "enabled" } else { "disabled" });
        if enabled {
            self.reconcile_quietly().await;
        } else {
            self.stop().await;
            self.lifecycle.disabled();
        }
        self.save_settings();
        self.publish_state();
    }

    /// Makes the running streams match the settings and publishes the state if
    /// anything changed.
    async fn reconcile(&mut self) {
        let before = self.state();
        self.reconcile_quietly().await;
        if self.state() != before {
            self.publish_state();
        }
    }

    async fn reconcile_quietly(&mut self) {
        if self.settings.enabled
            && self
                .running
                .as_ref()
                .is_some_and(|running| !running.has_failed())
            && (self.settings.capture_device_id.is_none()
                || self.settings.render_device_id.is_none())
        {
            self.refresh_defaults().await;
        }
        let streams = self.running.as_ref().map(|running| MainStreams {
            capture: &running.info().capture.device_id,
            render: &running.info().render.device_id,
            failed: running.has_failed(),
        });
        match main_action(&self.settings, self.defaults.as_ref(), streams) {
            MainAction::Stop => {
                self.stop().await;
                return;
            }
            MainAction::Keep => {
                self.reconcile_monitor().await;
                return;
            }
            MainAction::Restart => {
                info!("audio devices changed; reopening streams");
                self.stop().await;
            }
            MainAction::Start => {}
        }
        self.start().await;
    }

    async fn start(&mut self) {
        self.invalidate_defaults();
        let config = PassthroughConfig {
            chain: self.settings.chain.clone(),
            capture_device: self.settings.capture_device_id.clone(),
            render_device: self.settings.render_device_id.clone(),
            capture_channel: self.settings.capture_channel,
            low_latency: self.settings.low_latency,
            gain: db_to_gain(self.settings.gain_db),
            muted: self.settings.muted,
        };
        let removed = self.plugins.sync(&self.settings.chain).await;
        self.plugins.release(removed);
        let initial = self.plugins.initial(&self.settings.chain);
        let generation = self.lifecycle.begin_start();
        let failures = self.failures.clone();
        // Opening endpoints blocks on COM and the audio service; the plugin
        // nodes are created there too, once the sample rate is known.
        let started = tokio::task::spawn_blocking(move || {
            Passthrough::start_with(
                config,
                move |error| {
                    let _ = failures.send((generation, error));
                },
                initial,
            )
        })
        .await
        .expect("starting audio does not panic");

        match started {
            Ok(running) => {
                self.plugins.started(&self.settings.chain).await;
                let streams = running.info();
                info!(
                    "audio running: '{}' -> '{}' at {} Hz, periods {}/{} frames",
                    streams.capture.device_name,
                    streams.render.device_name,
                    streams.sample_rate,
                    streams.capture.period_frames,
                    streams.render.period_frames
                );
                self.running = Some(running);
                self.lifecycle.started(generation);
                self.reconcile_monitor().await;
            }
            Err(error) => {
                self.plugins.stopped();
                let message = error.to_string();
                if self.lifecycle.error.as_deref() != Some(message.as_str()) {
                    warn!("audio could not start: {message}");
                }
                self.lifecycle.failed(message, Instant::now());
            }
        }
    }

    fn invalidate_defaults(&mut self) {
        self.defaults = None;
        self.defaults_retry_at = None;
    }

    async fn refresh_defaults(&mut self) {
        if self.defaults.is_some()
            || self
                .defaults_retry_at
                .is_some_and(|deadline| Instant::now() < deadline)
        {
            return;
        }
        let devices = Arc::clone(&self.devices);
        match tokio::task::spawn_blocking(move || devices.list()).await {
            Ok(Ok(devices)) => {
                self.defaults = Some(DefaultEndpoints {
                    capture: default_id(&devices, DataFlow::Capture),
                    render: default_id(&devices, DataFlow::Render),
                });
                self.defaults_retry_at = None;
            }
            _ => self.defaults_retry_at = Some(Instant::now() + RETRY_INTERVAL),
        }
    }

    fn stop_monitor(&mut self) {
        self.lifecycle.monitor_detached();
        if let Some(running) = &mut self.running
            && running.monitor_info().is_some()
        {
            running.detach_monitor();
        }
    }

    async fn reconcile_monitor(&mut self) {
        if self.settings.enabled
            && self.settings.monitor_enabled
            && self.settings.monitor_device_id.is_none()
            && let Some(running) = &self.running
        {
            if running.monitor_failed() {
                self.invalidate_defaults();
            }
            self.refresh_defaults().await;
        }
        let attached = self.running.as_ref().and_then(|running| {
            running.monitor_info().map(|info| MonitorStream {
                endpoint: &info.device_id,
                failed: running.monitor_failed(),
            })
        });
        let main_render = self
            .running
            .as_ref()
            .map(|running| running.info().render.device_id.as_str());
        let now = Instant::now();
        let endpoint = match self.lifecycle.monitor_action(
            &self.settings,
            self.defaults.as_ref(),
            main_render,
            attached,
            now,
        ) {
            MonitorAction::Stop => {
                self.stop_monitor();
                self.lifecycle.clear_monitor_error();
                return;
            }
            MonitorAction::Keep => return,
            MonitorAction::Wait => {
                self.stop_monitor();
                return;
            }
            MonitorAction::Attach(endpoint) => endpoint.map(str::to_owned),
        };

        self.stop_monitor();
        let gain = db_to_gain(self.settings.gain_db);
        let running = self.running.as_mut().unwrap();
        match running.attach_monitor(endpoint.as_deref(), gain) {
            Ok(()) => {
                let monitor = &running.monitor_info().expect("monitor attached").device_id;
                if endpoint.is_none()
                    && let Some(defaults) = &mut self.defaults
                {
                    // A default may have appeared between the query and open.
                    defaults.render = Some(monitor.clone());
                }
                if !self.lifecycle.monitor_started(
                    &self.settings,
                    &running.info().render.device_id,
                    monitor,
                ) {
                    self.stop_monitor();
                }
            }
            Err(error) => {
                self.lifecycle
                    .monitor_failed(format!("Monitor unavailable: {error}"), now);
                if self.settings.monitor_device_id.is_none() {
                    // Refresh the default when the monitor is ready to retry.
                    self.defaults = None;
                    self.defaults_retry_at = Some(now + RETRY_INTERVAL);
                }
            }
        }
    }

    async fn stop(&mut self) {
        self.stop_monitor();
        self.lifecycle.stopped();
        self.meters.publish(None);
        if let Some(running) = self.running.take() {
            // Dropping joins the stream threads, which can take a moment.
            let _ = tokio::task::spawn_blocking(move || drop(running)).await;
            self.plugins.stopped();
            info!("audio stopped");
        }
    }
}

fn default_id(devices: &[AudioDevice], flow: DataFlow) -> Option<String> {
    devices
        .iter()
        .find(|device| device.flow == flow && device.is_default)
        .map(|device| device.id.clone())
}
