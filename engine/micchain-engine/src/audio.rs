//! Audio controller: owns the live microphone path and keeps it in the state
//! the settings ask for.
//!
//! This is control-plane code. It decides when streams are opened and closed
//! and reports what they are doing; it never touches samples. One task owns
//! all the state, so every change is serialized through its command queue.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::host::{CrashSite, PluginHost};
use crate::level_check::{LevelCheck, LevelReading};
use crate::meters::{AnalysisMemory, MeterDescriptor, MeterMemory};
use crate::patience::{GaveUp, Patience};
use crate::plugin_chain::{PluginManager, PluginStatus};
use crate::presets::PresetStore;
use micchain_core::cable::CableDelay;
use micchain_core::chain::ChainConfig;
use micchain_core::chain::ChainUpdate;
use micchain_core::devices::{AudioDevice, DataFlow, DeviceService};
use micchain_core::dsp::{InputChannels, db_to_gain};
use micchain_core::passthrough::{
    AudioError, CableHearing, Passthrough, PassthroughConfig, PassthroughInfo, StreamInfo, trials,
};
use serde::Serialize;
use serde_json::json;
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::time::{Instant, MissedTickBehavior};

use crate::protocol::{Outgoing, event};
use crate::settings::{
    self, AudioSettings, AudioSettingsPatch, HeadphoneSettingsPatch, PatchEffect,
};
use crate::{info, warn};

pub mod delay;
mod gain_lock;
mod headphones;
mod lifecycle;
mod mixes;
mod quick;
pub use gain_lock::GainLockState;
use gain_lock::{EventEffect, GainLockKeeper, Plan};
use quick::Quick;
mod sound_check;
mod voice;
use headphones::HeadphonePath;
pub use headphones::HeadphoneState;
use micchain_core::gain_lock::LockEvent;
pub use sound_check::SoundCheckState;
pub use voice::{DEFAULT_SECONDS as VOICE_SECONDS, VoiceRequest, VoiceState};
pub mod reconnect;
use lifecycle::{
    DefaultEndpoints, Lifecycle, MainAction, MainStreams, MonitorAction, MonitorStream,
    RETRY_INTERVAL, main_action, stalled_device,
};
use reconnect::{DeviceFallback, Resolution};

/// How long devices may take. Healthy ones need well under a second; trying
/// out exclusive mode or waking a Bluetooth headset takes a few.
const OPEN_LIMIT: Duration = Duration::from_secs(20);
const CLOSE_LIMIT: Duration = Duration::from_secs(10);
/// The monitor or an output of one of the user's mixes.
const OUTPUT_LIMIT: Duration = Duration::from_secs(8);
/// How long a client waits for the state before it gets the last one.
const STATE_LIMIT: Duration = Duration::from_secs(4);
const UNANSWERED: &str = "the device's driver isn't responding. yap keeps trying. If it stays like this, unplug the device and plug it in again, or restart Windows";

/// How often levels and counters are pushed to clients while audio runs.
const METER_INTERVAL: Duration = Duration::from_millis(25);
/// Spectrum and stage meter updates for the effect editors: about 30 a second.
const ANALYSIS_INTERVAL: Duration = Duration::from_millis(33);

/// Windows reports one device change as a burst of notifications: act after
/// this much quiet.
const DEVICE_CHANGE_SETTLE: Duration = Duration::from_millis(300);
/// The same while audio waits for a device to come back.
const WAITING_SETTLE: Duration = Duration::from_millis(100);
/// Notifications that never pause must not hold audio up.
const DEVICE_CHANGE_SETTLE_MAX: Duration = Duration::from_secs(1);

/// How long a cable check keeps listening after the last request for it.
const CABLE_CHECK_SPAN: Duration = Duration::from_secs(5);

/// Plugin state edited in an editor is saved at most this often.
const PLUGIN_SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// While an app keeps moving the input level and the gain lock keeps putting
/// it back, clients hear about it at most this often.
const GAIN_LOCK_PUBLISH_INTERVAL: Duration = Duration::from_millis(500);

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
    /// The device the monitor plays on now.
    pub monitor_device: Option<String>,
    /// One entry per plugin effect in the chain.
    pub plugins: Vec<PluginStatus>,
    /// Why plugins are paused, when they are.
    pub plugins_suspended: Option<String>,
    /// Sum of the latencies the loaded plugins report, in samples at the
    /// running rate. Not compensated; reported once processing is set up.
    pub plugin_latency_samples: u32,
    /// Delay the built-in effects add, in samples at the running rate: noise
    /// suppression in inline mode. Not in the measured latency, like plugin
    /// latency; 0 while stopped.
    pub effect_latency_samples: u32,
    /// Chosen devices that are missing, which audio waits for. Empty when
    /// every chosen device was found, or audio still runs on it.
    pub device_fallbacks: Vec<DeviceFallback>,
    /// The headphone path, which runs independently of the microphone.
    pub headphones: HeadphoneState,
    /// The gain lock, which holds the Windows level of the input.
    pub gain_lock: GainLockState,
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
    ConfigureHeadphones(
        HeadphoneSettingsPatch,
        oneshot::Sender<Result<AudioState, String>>,
    ),
    SetHeadphoneChain(ChainConfig, oneshot::Sender<Result<AudioState, String>>),
    SetEnabled(bool, oneshot::Sender<AudioState>),
    /// Resume paused plugins and retry quarantined ones, or retry one instance.
    ResumePlugins(Option<String>, oneshot::Sender<AudioState>),
    /// The plain-text report behind "Copy diagnostics".
    Diagnostics(oneshot::Sender<String>),
    /// Listen to the output cable's recording side for a few seconds more.
    CheckCable(oneshot::Sender<Result<CableHearing, String>>),
    /// Where the running path's delay comes from.
    Delay(oneshot::Sender<Result<delay::DelayBreakdown, String>>),
    /// Start measuring the input level (true), or say how a check went.
    CheckLevel(bool, oneshot::Sender<Result<LevelReading, String>>),
    /// Open the control panel of the input's ASIO driver.
    AsioPanel(oneshot::Sender<Result<serde_json::Value, String>>),
    /// A panel shown in this process closed: try its driver again.
    AsioPanelClosed,
    /// Reopen the streams, so the input tries its ASIO driver again.
    RetryAsio(oneshot::Sender<AudioState>),
    /// Start, stop or look at the sound check.
    SoundCheck(
        SoundCheckRequest,
        oneshot::Sender<Result<SoundCheckState, String>>,
    ),
    /// Record a voice, suggest effects for it, or compare both.
    Voice(VoiceRequest, oneshot::Sender<Result<VoiceState, String>>),
    /// The worker for a suggestion is done.
    VoiceDone(
        u64,
        Box<Result<crate::voice_work::Worked, crate::voice_work::Problem>>,
    ),
    Shutdown(oneshot::Sender<()>),
}

/// What a `soundCheck.*` request asks for.
#[derive(Debug, Clone, Copy)]
pub enum SoundCheckRequest {
    /// Record this many seconds of the processed microphone, then play them
    /// on the monitor.
    Start(f32),
    Stop,
    State,
}

#[derive(Debug)]
pub enum PresetCommand {
    List,
    Save(String),
    Load(String),
    Export(String),
    Import(String),
    Delete(String),
}

/// Cloneable handle to the controller task.
#[derive(Clone)]
pub struct AudioHandle {
    quick: Arc<Quick>,
    commands: mpsc::Sender<Command>,
    enabled: watch::Receiver<bool>,
    meters: MeterDescriptor,
    analysis: MeterDescriptor,
    headphone_analysis: MeterDescriptor,
    mixer_analysis: MeterDescriptor,
    plugins: PluginHost,
    compat: crate::compat::CompatStore,
}

impl AudioHandle {
    pub fn meters(&self) -> MeterDescriptor {
        self.meters.clone()
    }
    pub fn analysis(&self) -> MeterDescriptor {
        self.analysis.clone()
    }
    pub fn headphone_analysis(&self) -> MeterDescriptor {
        self.headphone_analysis.clone()
    }
    /// The spectrum of the mixer channel listened to.
    pub fn mixer_analysis(&self) -> MeterDescriptor {
        self.mixer_analysis.clone()
    }
    /// The plugin host, for editor and parameter requests.
    pub fn plugins(&self) -> PluginHost {
        self.plugins.clone()
    }
    /// What each plugin did the first time it was used.
    pub fn compat(&self) -> crate::compat::CompatStore {
        self.compat.clone()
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
        // While the controller loads a plugin or opens a device, the state it
        // published last is better than none.
        match tokio::time::timeout(STATE_LIMIT, self.ask(Command::GetState)).await {
            Ok(state) => state,
            Err(_) => match self.quick.last() {
                Some(state) => Some(state),
                None => self.ask(Command::GetState).await,
            },
        }
    }

    /// Devices, formats, the buffer plan, counters and plugins, as text.
    pub async fn diagnostics(&self) -> Option<String> {
        self.ask(Command::Diagnostics).await
    }

    /// Whether yap's sound reaches the recording side of the cable it plays
    /// into. Each call keeps the check going for a few seconds more.
    pub async fn check_cable(&self) -> Option<Result<CableHearing, String>> {
        self.ask(Command::CheckCable).await
    }

    /// Where the running path's delay comes from: the input buffer, the
    /// pacing margin, each effect, the output buffer and the device or cable.
    pub async fn delay(&self) -> Option<Result<delay::DelayBreakdown, String>> {
        self.ask(Command::Delay).await
    }

    /// "Talk for 5 seconds": `start` begins measuring the input level; every
    /// call says how far the check is, or what it found.
    pub async fn check_level(&self, start: bool) -> Option<Result<LevelReading, String>> {
        self.ask(|reply| Command::CheckLevel(start, reply)).await
    }

    /// Starts, stops or reports the sound check: a few seconds of the
    /// processed microphone, recorded and then played on the monitor.
    pub async fn sound_check(
        &self,
        request: SoundCheckRequest,
    ) -> Option<Result<SoundCheckState, String>> {
        self.ask(|reply| Command::SoundCheck(request, reply)).await
    }

    /// "Tune my voice": a short recording, a suggestion for it, and both to
    /// compare on the monitor.
    pub async fn voice(&self, request: VoiceRequest) -> Option<Result<VoiceState, String>> {
        self.ask(|reply| Command::Voice(request, reply)).await
    }

    /// Opens the control panel of the ASIO driver the input uses, or tried.
    pub async fn asio_panel(&self) -> Option<Result<serde_json::Value, String>> {
        self.ask(Command::AsioPanel).await
    }

    /// Reopens the streams so the input tries its ASIO driver again, after
    /// its buffer was changed in a panel yap did not open.
    pub async fn retry_asio(&self) -> Option<AudioState> {
        self.ask(Command::RetryAsio).await
    }

    pub async fn configure(&self, patch: AudioSettingsPatch) -> Option<Result<AudioState, String>> {
        self.mute_early(&patch);
        self.configure_in_turn(patch).await
    }

    /// Mutes or unmutes at once if `patch` asks for that; the rest of it, and
    /// saving it, still takes [`Self::configure_in_turn`].
    pub fn mute_early(&self, patch: &AudioSettingsPatch) {
        if let Some(muted) = patch.muted {
            self.quick.mute(muted);
        }
    }

    /// Like [`Self::configure`], for a patch that had its [`Self::mute_early`].
    pub async fn configure_in_turn(
        &self,
        patch: AudioSettingsPatch,
    ) -> Option<Result<AudioState, String>> {
        self.ask(|reply| Command::Configure(patch, reply)).await
    }

    /// Changes the headphone path's devices, volume or whether it runs.
    pub async fn configure_headphones(
        &self,
        patch: HeadphoneSettingsPatch,
    ) -> Option<Result<AudioState, String>> {
        self.ask(|reply| Command::ConfigureHeadphones(patch, reply))
            .await
    }

    /// Replaces the headphone chain; built-in effects only.
    pub async fn set_headphone_chain(
        &self,
        chain: ChainConfig,
    ) -> Option<Result<AudioState, String>> {
        self.ask(|reply| Command::SetHeadphoneChain(chain, reply))
            .await
    }

    pub async fn set_enabled(&self, enabled: bool) -> Option<AudioState> {
        self.ask(|reply| Command::SetEnabled(enabled, reply)).await
    }

    /// Stops the streams and ends the controller task.
    pub async fn shutdown(&self) {
        let _ = self.ask(Command::Shutdown).await;
    }

    /// Whether the microphone or headphone path is meant to be running. While
    /// one is, the engine has work to do even with no client connected.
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
    /// The channels and the user's mixes, whose outputs play while the
    /// microphone path runs.
    pub channels: Arc<crate::channels::Channels>,
    pub meters: MeterMemory,
    pub analysis: AnalysisMemory,
    pub headphone_analysis: AnalysisMemory,
    pub mixer_analysis: AnalysisMemory,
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
    let own_commands = commands.downgrade();
    let (failures, failure_inbox) = mpsc::unbounded_channel();
    let (headphone_failures, headphone_failure_inbox) = mpsc::unbounded_channel();
    let (gain_lock_events, gain_lock_inbox) = mpsc::unbounded_channel();
    let (enabled_tx, enabled) = watch::channel(settings.enabled || settings.headphones.enabled);
    let descriptor = config.meters.descriptor();
    let analysis = config.analysis.descriptor();
    let headphone_analysis = config.headphone_analysis.descriptor();
    let mixer_analysis = config.mixer_analysis.descriptor();
    let trials_path = config
        .settings_path
        .as_ref()
        .map(|path| path.with_file_name("exclusive-periods.json"));
    let trials: Vec<trials::Trial> = trials_path
        .as_ref()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    if !trials.is_empty() {
        trials::remember(trials);
    }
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
    let voice = voice::Voice::new(config.plugin_probe.clone());
    let mut plugins = PluginManager::new(host.clone(), folder, config.plugin_probe);
    plugins.recover(last_crash, &settings.chain);
    let compat = plugins.compat();
    let quick = Arc::new(Quick::default());
    let controller = Controller {
        quick: Arc::clone(&quick),
        opening: Patience::default(),
        opened: None,
        monitor_opening: Patience::default(),
        monitor_opened: None,
        direct_asked: None,
        plugin_hung: false,
        plugins,
        last_plugin_save: Instant::now(),
        meters: config.meters,
        analysis: config.analysis,
        mixer_analysis: config.mixer_analysis,
        presets,
        settings,
        settings_path: config.settings_path,
        trials_saved: trials::remembered(),
        trials_path,
        devices: config.devices,
        events: config.events,
        running: None,
        lifecycle: Lifecycle::default(),
        defaults: None,
        devices_seen: None,
        fallbacks: Vec::new(),
        replaced_ids: HashMap::new(),
        defaults_retry_at: None,
        failures,
        headphones: HeadphonePath::new(headphone_failures, config.headphone_analysis),
        enabled_tx,
        removed_plugins: ChainConfig::default(),
        plugin_state_dirty: false,
        level_check: LevelCheck::default(),
        own_commands,
        gain_lock: GainLockKeeper::new(gain_lock_events),
        gain_lock_publish_at: None,
        sound_check: sound_check::SoundCheck::default(),
        voice,
        channels: config.channels,
        mix_outputs: mixes::MixOutputs::default(),
    };
    tokio::spawn(controller.run(
        inbox,
        failure_inbox,
        headphone_failure_inbox,
        gain_lock_inbox,
        config.device_changes,
    ));
    Ok(AudioHandle {
        quick,
        commands,
        enabled,
        meters: descriptor,
        analysis,
        headphone_analysis,
        mixer_analysis,
        plugins: host,
        compat,
    })
}

/// The devices a path was opened with: input, output and ASIO driver.
type OpenedWith = (Option<String>, Option<String>, Option<String>);

struct Controller {
    quick: Arc<Quick>,
    opening: Patience,
    /// What was opened last, to not try the same again while that hangs.
    opened: Option<OpenedWith>,
    monitor_opening: Patience,
    monitor_opened: Option<Option<String>>,
    /// The headphones the running input was asked to open with itself.
    direct_asked: Option<String>,
    /// Whether clients were told that a plugin hangs.
    plugin_hung: bool,
    plugins: PluginManager,
    last_plugin_save: Instant,
    meters: MeterMemory,
    analysis: AnalysisMemory,
    mixer_analysis: AnalysisMemory,
    presets: PresetStore,
    settings: AudioSettings,
    settings_path: Option<PathBuf>,
    /// Where the answers of exclusive-mode trials are kept, and what it holds.
    trials_path: Option<PathBuf>,
    trials_saved: Vec<trials::Trial>,
    devices: Arc<DeviceService>,
    events: broadcast::Sender<Arc<str>>,
    running: Option<Passthrough>,
    lifecycle: Lifecycle,
    defaults: Option<DefaultEndpoints>,
    /// The active endpoints at the same listing as `defaults`.
    devices_seen: Option<Vec<AudioDevice>>,
    /// Saved devices the running path does not use, from the last listing.
    fallbacks: Vec<DeviceFallback>,
    /// Endpoint IDs a device was found again without, to the ID it has now,
    /// so a client that still shows the old one does not undo the switch.
    replaced_ids: HashMap<String, String>,
    defaults_retry_at: Option<Instant>,
    failures: mpsc::UnboundedSender<(u64, AudioError)>,
    headphones: HeadphonePath,
    enabled_tx: watch::Sender<bool>,
    /// Plugins taken out lately, with their settings, for undo.
    removed_plugins: ChainConfig,
    plugin_state_dirty: bool,
    /// "Talk for 5 seconds", fed from the meter tick.
    level_check: LevelCheck,
    /// For work that finishes on another thread, such as an ASIO panel.
    /// Weak, so the controller still ends when every handle is gone.
    own_commands: mpsc::WeakSender<Command>,
    gain_lock: GainLockKeeper,
    /// When to tell clients about levels the gain lock put back.
    gain_lock_publish_at: Option<Instant>,
    sound_check: sound_check::SoundCheck,
    voice: voice::Voice,
    /// The user's mixes, kept with the channels.
    channels: Arc<crate::channels::Channels>,
    /// Their outputs on the running path.
    mix_outputs: mixes::MixOutputs,
}

impl Controller {
    async fn run(
        mut self,
        mut inbox: mpsc::Receiver<Command>,
        mut failures: mpsc::UnboundedReceiver<(u64, AudioError)>,
        mut headphone_failures: mpsc::UnboundedReceiver<(u64, AudioError)>,
        mut gain_lock_events: mpsc::UnboundedReceiver<(u64, LockEvent)>,
        device_changes: Arc<Notify>,
    ) {
        let mut meters = tokio::time::interval(METER_INTERVAL);
        meters.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut analysis = tokio::time::interval(ANALYSIS_INTERVAL);
        analysis.set_missed_tick_behavior(MissedTickBehavior::Skip);

        // For clients that connect while plugins load and devices open.
        self.quick.publish(&self.state());
        // Bring the path up if it was enabled when the engine last ran.
        if self.settings.enabled {
            self.reconcile().await;
        } else {
            let removed = self.plugins.sync(&self.settings.chain).await;
            self.plugins.release(removed);
            if self.settings.headphones.enabled {
                self.reconcile_headphones().await;
            }
            self.publish_state();
        }
        // Puts Windows' output back if the engine stopped without doing so.
        self.sync_windows_output().await;
        // The microphone reconcile above starts it too; this covers a path
        // that is off.
        self.reconcile_gain_lock().await;

        loop {
            let retry_at = self.lifecycle.retry_at;
            let headphone_retry_at = self.headphones.retry_at;
            let gain_lock_publish_at = self.gain_lock_publish_at;
            let forget_voice_at = self.voice.forget_at();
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
                    Some(Command::Diagnostics(reply)) => {
                        let _ = reply.send(self.diagnostics().await);
                    }
                    Some(Command::CheckCable(reply)) => {
                        let result = match &mut self.running {
                            Some(running) => running.check_cable(CABLE_CHECK_SPAN),
                            None => Err("audio is not running".to_owned()),
                        };
                        let _ = reply.send(result);
                    }
                    Some(Command::Delay(reply)) => {
                        let _ = reply.send(self.delay());
                    }
                    Some(Command::CheckLevel(start, reply)) => {
                        let now = Instant::now();
                        self.level_check.expire(now);
                        if self.running.is_none() {
                            // Meter ticks only feed a check while audio runs.
                            self.level_check
                                .abandon("Audio stopped before the check finished.");
                        }
                        let result = if start && self.running.is_none() {
                            Err("Audio is not running. Start it, then try again.".to_owned())
                        } else {
                            if start {
                                self.level_check.start(now);
                            }
                            Ok(self.level_check.reading(now))
                        };
                        let _ = reply.send(result);
                    }
                    Some(Command::AsioPanel(reply)) => {
                        let _ = reply.send(self.asio_panel());
                    }
                    Some(Command::SoundCheck(request, reply)) => {
                        if matches!(request, SoundCheckRequest::Start(_)) {
                            self.voice.playing = false;
                        }
                        let _ = reply.send(self.sound_check_request(request).await);
                    }
                    Some(Command::Voice(request, reply)) => {
                        let _ = reply.send(self.voice_request(request).await);
                    }
                    Some(Command::VoiceDone(id, result)) => {
                        self.voice.finished(id, *result);
                    }
                    Some(Command::AsioPanelClosed) => {
                        let declined = self
                            .running
                            .as_ref()
                            .is_some_and(|running| running.info().capture.asio_driver.is_none());
                        if self.settings.enabled && declined {
                            self.restart_streams().await;
                        }
                    }
                    Some(Command::RetryAsio(reply)) => {
                        if self.settings.enabled {
                            self.restart_streams().await;
                        }
                        let _ = reply.send(self.state());
                    }
                    Some(Command::Configure(patch, reply)) => {
                        let _ = reply.send(self.configure(patch).await);
                    }
                    Some(Command::ConfigureHeadphones(patch, reply)) => {
                        let _ = reply.send(self.configure_headphones(patch).await);
                    }
                    Some(Command::SetHeadphoneChain(chain, reply)) => {
                        let _ = reply.send(self.set_headphone_chain(chain).await);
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
                        let error = error.to_string();
                        let stalled = self.running.as_ref().and_then(|running| {
                            let streams = running.info();
                            stalled_device(&error, &streams.capture.device_name, &streams.render.device_name)
                                .map(|(what, device)| (what, device.to_owned()))
                        });
                        self.stop().await;
                        // Usually a device was unplugged; the device-change
                        // notification that follows triggers the real retry.
                        let was_stuck = self.lifecycle.is_stuck();
                        self.lifecycle.failed(
                            error,
                            stalled.as_ref().map(|(what, device)| (*what, device.as_str())),
                            Instant::now(),
                        );
                        if self.lifecycle.is_stuck() && !was_stuck {
                            warn!("{}", self.lifecycle.error.as_deref().unwrap_or_default());
                        }
                        if self.settings.headphones.enabled {
                            self.reconcile_headphones().await;
                        }
                        self.publish_state();
                    }
                }
                Some((generation, error)) = headphone_failures.recv() => {
                    self.headphones_failed(generation, error).await;
                }
                Some((generation, event)) = gain_lock_events.recv() => {
                    self.gain_lock_event(generation, event);
                }
                () = async { tokio::time::sleep_until(gain_lock_publish_at.unwrap()).await }, if gain_lock_publish_at.is_some() => {
                    self.gain_lock_publish_at = None;
                    self.publish_state();
                }
                () = async { tokio::time::sleep_until(forget_voice_at.unwrap()).await }, if forget_voice_at.is_some() => {
                    info!("tune my voice: left alone, so the recording is gone");
                    self.forget_voice().await;
                }
                () = async { tokio::time::sleep_until(headphone_retry_at.unwrap()).await }, if headphone_retry_at.is_some() => {
                    let before = self.state();
                    self.reconcile_headphones().await;
                    if self.state() != before {
                        self.publish_state();
                    }
                }
                () = device_changes.notified() => {
                    // Let the burst settle, then check whether the devices we
                    // should be using are still the ones we are using.
                    let latest = Instant::now() + DEVICE_CHANGE_SETTLE_MAX;
                    let quiet = if self.settings.enabled && self.running.is_none() {
                        WAITING_SETTLE
                    } else {
                        DEVICE_CHANGE_SETTLE
                    };
                    loop {
                        let settled = latest.min(Instant::now() + quiet);
                        tokio::select! {
                            biased;
                            () = tokio::time::sleep_until(settled) => break,
                            () = device_changes.notified() => {}
                        }
                    }
                    self.invalidate_defaults();
                    if self.settings.enabled {
                        self.lifecycle.devices_changed();
                        self.reconcile().await;
                    } else if self.settings.headphones.enabled {
                        let before = self.state();
                        self.reconcile_headphones().await;
                        if self.state() != before {
                            self.publish_state();
                        }
                    }
                }
                () = async { tokio::time::sleep_until(retry_at.unwrap()).await }, if retry_at.is_some() => {
                    if self.lifecycle.retry_due(self.settings.enabled, Instant::now()) {
                        self.invalidate_defaults();
                        self.reconcile().await;
                    }
                }
                _ = analysis.tick(), if self.running.is_some() || self.headphones.is_running() => {
                    let frame = self.running.as_mut().map(|running| running.analyze());
                    self.analysis.publish(frame);
                    if let Some(running) = &mut self.running {
                        self.voice.step(running.analyzer(), Instant::now());
                    }
                    let mixer = &mut self.mixer_analysis;
                    micchain_core::mix::Bus::get().spectrum(|frame| mixer.publish(frame));
                    self.headphones.publish_analysis();
                }
                _ = meters.tick(), if self.running.is_some() || self.headphones.is_running() || self.plugin_state_dirty || self.plugins.has_loaded() || self.plugins.is_waiting() => {
                    self.headphones.tidy();
                    let faulted = self.plugins.take_faults();
                    if !faulted.is_empty() {
                        self.contain(faulted).await;
                    }
                    if self.plugins.take_ready() {
                        info!("plugins that waited go into the chain now");
                        if let Err(error) = self.set_chain(self.settings.chain.clone()).await {
                            warn!("could not put them in: {error}");
                        }
                    }
                    let hung = self.plugins.host().is_hung();
                    if hung != self.plugin_hung {
                        self.plugin_hung = hung;
                        self.publish_state();
                    }
                    if self.plugins.host().take_dirty() {
                        self.plugin_state_dirty = true;
                    }
                    if self.plugins.take_latency_changes() {
                        // A plugin changed its latency while running (a
                        // lookahead or quality setting): show the new total.
                        self.publish_state();
                    }
                    if self.plugin_state_dirty && self.last_plugin_save.elapsed() >= PLUGIN_SAVE_INTERVAL {
                        self.plugin_state_dirty = false;
                        self.last_plugin_save = Instant::now();
                        let mut chain = self.settings.chain.clone();
                        self.plugins.refresh_states(&mut chain).await;
                        self.settings.chain = chain;
                        self.save_settings();
                    }
                    if self.running.is_some() && self.lifecycle.healthy(Instant::now()) {
                        info!("audio has run long enough that its devices work again");
                        self.publish_state();
                    }
                    if self.running.is_some() {
                        self.tick_sound_check().await;
                    }
                    let Some(running) = &mut self.running else { continue };
                    running.drop_retired();
                    let stats = running.stats();
                    self.level_check.observe(stats.input_peak, Instant::now());
                    self.meters.publish(Some(&stats));
                    if self.lifecycle.monitor_wanted(&self.settings)
                        || running.monitor_info().is_some()
                        || self.lifecycle.monitor_error.is_some()
                    {
                        let before = self.lifecycle.monitor_error.clone();
                        self.reconcile_monitor().await;
                        if before != self.lifecycle.monitor_error {
                            self.publish_state();
                        }
                    }
                    // After the monitor, so a mix is never sent to it.
                    if let Some(running) = &mut self.running {
                        self.mix_outputs.reconcile(running, &self.channels).await;
                    }
                }
            }
        }
    }

    async fn set_chain(&mut self, mut chain: ChainConfig) -> Result<AudioState, String> {
        chain.validate()?;
        PluginManager::assign_ids(&mut chain);
        if PluginManager::loses_plugins(&self.settings.chain, &chain) {
            self.plugins.refresh_states(&mut self.settings.chain).await;
            PluginManager::keep_removed(&mut self.removed_plugins, &self.settings.chain, &chain);
        }
        PluginManager::merge_states(&mut chain, &self.settings.chain);
        PluginManager::merge_states(&mut chain, &self.removed_plugins);
        chain.validate()?;
        let removed = self.plugins.sync(&chain).await;
        if let Some(running) = &mut self.running {
            let rate = running.info().sample_rate;
            let update = self.plugins.update(&chain, rate, &removed).await?;
            if !Self::push_update(running, update).await {
                // The audio thread is not taking updates; reopen the path.
                self.stop().await;
                self.plugins.release(removed);
                self.settings.chain = chain;
                self.reconcile_quietly().await;
                self.save_settings();
                return Ok(self.publish_and_return_state());
            }
        }
        let had_removed = !removed.is_empty();
        self.plugins.release(removed);
        if self.plugins.host().take_dirty() {
            self.plugin_state_dirty = true;
        }
        if self.plugin_state_dirty || had_removed {
            self.plugin_state_dirty = false;
            self.last_plugin_save = Instant::now();
            self.plugins.refresh_states(&mut chain).await;
        }
        self.settings.chain = chain;
        self.save_settings();
        Ok(self.publish_and_return_state())
    }

    /// Hands `update` to the running path, waiting for a running crossfade to
    /// finish. `false` when the audio thread is not taking updates.
    async fn push_update(running: &mut Passthrough, mut update: ChainUpdate) -> bool {
        // The audio thread takes one update per 5 ms crossfade.
        for _ in 0..=200 {
            match running.update_chain(update) {
                Ok(()) => return true,
                Err(_) if running.has_failed() => return false,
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
        if let Some(running) = &mut self.running {
            let rate = running.info().sample_rate;
            match self
                .plugins
                .update(&self.settings.chain, rate, &faulted)
                .await
            {
                Ok(update) => {
                    if !Self::push_update(running, update).await {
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
        if !self.plugins.resume(id.as_deref()) {
            return;
        }
        // Loaded into the running chain like any other edit: plugins can take
        // seconds to load, and the microphone keeps going meanwhile.
        if let Err(error) = self.set_chain(self.settings.chain.clone()).await {
            warn!("could not resume plugins: {error}");
            self.publish_state();
        }
    }

    /// Stops audio, saves plugin state and releases plugins: a clean exit.
    async fn shut_down(&mut self) {
        self.stop().await;
        self.headphones_off().await;
        if let Some(lock) = self.gain_lock.stop() {
            let _ = Patience::default()
                .run(CLOSE_LIMIT, move || drop(lock))
                .await;
        }
        let mut chain = self.settings.chain.clone();
        self.plugins.refresh_states(&mut chain).await;
        self.settings.chain = chain;
        self.save_settings();
        self.plugins.shutdown().await;
    }

    async fn preset(&mut self, command: PresetCommand) -> Result<serde_json::Value, String> {
        match command {
            PresetCommand::List => Ok(self.preset_list()),
            PresetCommand::Save(name) => {
                let mut chain = self.settings.chain.clone();
                self.plugins.refresh_states(&mut chain).await;
                self.presets.save(name, chain)?;
                Ok(self.preset_list())
            }
            PresetCommand::Load(name) => {
                let (mut chain, left_out) = self.presets.load(&name)?;
                if !left_out.is_empty() {
                    warn!(
                        "a preset was loaded without {}: not in the plugin list",
                        left_out.join(", ")
                    );
                }
                // Fresh instances, created from the preset's own plugin state.
                PluginManager::renew_ids(&mut chain);
                let mut state = json!(self.set_chain(chain).await?);
                state["leftOut"] = json!(left_out);
                Ok(state)
            }
            PresetCommand::Export(name) => Ok(json!({ "json": self.presets.export(&name)? })),
            PresetCommand::Import(text) => {
                self.presets.import(text)?;
                Ok(self.preset_list())
            }
            PresetCommand::Delete(name) => {
                self.presets.delete(&name)?;
                Ok(self.preset_list())
            }
        }
    }

    /// The saved presets' names, and when each was last written ("presets.manage.v1").
    fn preset_list(&self) -> serde_json::Value {
        json!({ "names": self.presets.list(), "modified": self.presets.modified() })
    }

    fn state(&self) -> AudioState {
        let mut settings = self.settings.clone();
        settings.chain = PluginManager::strip_states(&self.settings.chain);
        AudioState {
            plugins: self.plugins.statuses(&self.settings.chain),
            plugins_suspended: self.plugins.suspended().map(str::to_owned),
            plugin_latency_samples: self.plugins.chain_latency_samples(&self.settings.chain),
            effect_latency_samples: self.running.as_ref().map_or(0, |running| {
                self.settings
                    .chain
                    .effect_latency_samples(running.info().sample_rate)
            }),
            status: match (&self.running, self.settings.enabled) {
                (Some(_), _) => AudioStatus::Running,
                (None, true) => AudioStatus::Recovering,
                (None, false) => AudioStatus::Stopped,
            },
            error: self.lifecycle.error.clone(),
            monitor_error: self.lifecycle.monitor_error.clone(),
            monitor_device: self
                .running
                .as_ref()
                .and_then(Passthrough::monitor_info)
                .map(|info| info.device_id.clone()),
            device_fallbacks: self.fallbacks.clone(),
            headphones: self.headphones.state(&self.settings.headphones),
            gain_lock: self.gain_lock.state().clone(),
            settings,
            streams: self.running.as_ref().map(|running| running.info().clone()),
        }
    }

    fn delay(&self) -> Result<delay::DelayBreakdown, String> {
        let running = self.running.as_ref().ok_or("audio is not running")?;
        let mut delay = delay::breakdown(
            running.delay(),
            running.info(),
            &self.settings.chain,
            self.settings.monitor_tap,
            |id| self.plugins.latency_samples(id),
        );
        // Through the headphone path, its own delay comes on top.
        let beyond = running
            .monitor_info()
            .and_then(|info| {
                let chain = &self.settings.headphones.chain;
                self.headphones.beyond_ms(&info.device_id, chain)
            })
            .unwrap_or(0.0);
        delay.monitor_ms = running
            .monitor_stats()
            .map(|stats| stats.latency_ms)
            .filter(|ms| *ms > 0.0)
            .map(|ms| ms + delay.heard_effects_ms + beyond);
        Ok(delay)
    }

    async fn diagnostics(&mut self) -> String {
        let devices = Arc::clone(&self.devices);
        let (listed, windows) = tokio::task::spawn_blocking(move || {
            (
                devices.list().map_err(|error| error.to_string()),
                crate::diagnostics::windows_version(),
            )
        })
        .await
        .unwrap_or_else(|error| (Err(error.to_string()), None));
        let state = self.state();
        let stats = self.running.as_ref().map(Passthrough::stats);
        let plugins = self.plugins.compat().list();
        let mut text = crate::diagnostics::report(&crate::diagnostics::Snapshot {
            engine_version: env!("CARGO_PKG_VERSION"),
            windows,
            devices: listed.as_deref().map_err(Clone::clone),
            state: &state,
            stats: stats.as_ref(),
            plugins: &plugins,
            profile: std::env::var("USERPROFILE").ok(),
        });
        // The user's mixes and how each output is doing.
        let mixes = self.channels.mixes();
        if !mixes.is_empty() {
            use std::fmt::Write as _;
            let _ = writeln!(text, "\nMixes");
            let infos = self
                .running
                .as_ref()
                .map(Passthrough::mix_outputs)
                .unwrap_or_default();
            for mix in &mixes {
                let _ = writeln!(
                    text,
                    "  {} ({}): mic {:.0}%, {} channel level(s){}",
                    mix.name,
                    mix.id,
                    mix.mic * 100.0,
                    mix.levels.len(),
                    if mix.muted { ", muted" } else { "" }
                );
                for output in &mix.outputs {
                    let info = infos.iter().find(|info| {
                        info.stream
                            .device_id
                            .eq_ignore_ascii_case(&output.device_id)
                    });
                    let detail = match (info, &output.error) {
                        (Some(info), _) => format!(
                            "{} Hz, period {} frames, {} underruns, {} dropped, {:.1} ms",
                            info.stream.sample_rate,
                            info.stream.period_frames,
                            info.underruns,
                            info.dropped_frames,
                            info.latency_ms
                        ),
                        (None, Some(error)) => error.clone(),
                        (None, None) => "not playing".to_owned(),
                    };
                    let name = output.device_name.as_deref().unwrap_or(&output.device_id);
                    let _ = writeln!(text, "    -> {name}: {detail}");
                }
            }
        }
        text
    }

    fn publish_state(&self) {
        let _ = self.publish_and_return_state();
    }

    /// Tells the server whether a path is meant to run, so it stays up.
    fn sync_enabled(&self) {
        let wanted = self.settings.enabled || self.settings.headphones.enabled;
        let _ = self.enabled_tx.send_if_modified(|enabled| {
            let changed = *enabled != wanted;
            *enabled = wanted;
            changed
        });
    }

    fn publish_and_return_state(&self) -> AudioState {
        self.sync_enabled();
        let state = self.state();
        self.quick.publish(&state);
        let line = Outgoing::event(event::AUDIO_STATE, json!(&state)).to_line();
        let _ = self.events.send(line.into());
        state
    }

    fn save_settings(&self) {
        if let Some(path) = &self.settings_path
            && let Err(error) = settings::save(path, &self.settings)
        {
            warn!("could not save settings to {}: {error}", path.display());
        }
    }

    async fn configure(&mut self, mut patch: AudioSettingsPatch) -> Result<AudioState, String> {
        for id in [
            &mut patch.capture_device_id,
            &mut patch.render_device_id,
            &mut patch.monitor_device_id,
        ] {
            if let Some(Some(old)) = id
                && let Some(new) = self.replaced_ids.get(old.as_str())
            {
                *old = new.clone();
            }
        }
        let asked = patch.muted;
        let applied = self.settings.apply(patch);
        if let Some(asked) = asked {
            self.quick.settled(asked);
        }
        let muted = self.quick.muted(self.settings.muted);
        if asked.is_some()
            && let Some(running) = &self.running
        {
            running.set_muted(muted);
        }
        let mut effect = applied?;
        if matches!(effect, PatchEffect::Levels | PatchEffect::Monitoring)
            && let Some(running) = &self.running
            && needs_reopen(&running.info().capture, self.settings.input_channels())
        {
            effect = PatchEffect::Streams;
        }
        if matches!(effect, PatchEffect::Streams | PatchEffect::Monitoring) {
            // Note the chosen devices' names now, so they can be found again
            // even if audio is off.
            self.resolve_saved_devices().await;
        }
        if effect == PatchEffect::Monitoring && self.direct_needs_reopen().await {
            effect = PatchEffect::Streams;
        }
        match effect {
            PatchEffect::Nothing => return Ok(self.state()),
            PatchEffect::Levels | PatchEffect::Monitoring => {
                if let Some(running) = &self.running {
                    running.set_gain(db_to_gain(self.settings.gain_db));
                    running.set_muted(muted);
                    running.set_monitor_gain(db_to_gain(self.settings.gain_db));
                    running.set_monitor_tap(self.settings.monitor_tap);
                    running.set_input_channels(self.settings.input_channels());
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
        self.reconcile_gain_lock().await;
        self.save_settings();
        Ok(self.publish_and_return_state())
    }

    async fn restart_streams(&mut self) {
        self.stop().await;
        self.reconcile_quietly().await;
        self.publish_state();
    }

    /// Opens the panel of the ASIO driver the input runs on, or else the one
    /// it tried, the one chosen, or the one its device has.
    fn asio_panel(&mut self) -> Result<serde_json::Value, String> {
        let capture = self.running.as_ref().map(|running| &running.info().capture);
        if let (Some(running), Some(name)) = (
            &self.running,
            capture.and_then(|capture| capture.asio_driver.clone()),
        ) && running.open_asio_panel()
        {
            return Ok(json!({ "driver": name, "running": true }));
        }
        let name = capture
            .and_then(|capture| capture.asio_tried.clone())
            .or_else(|| self.settings.asio_driver.clone())
            .or_else(|| {
                let drivers = micchain_core::asio::drivers();
                capture
                    .and_then(|capture| {
                        micchain_core::asio::driver_for_endpoint(&capture.device_name, &drivers)
                    })
                    .map(|driver| driver.name.clone())
            })
            .ok_or_else(|| "no ASIO driver is chosen or in use for the input".to_owned())?;
        let commands = self.own_commands.clone();
        micchain_core::passthrough::show_asio_panel(&name, move |shown| {
            if shown && let Some(commands) = commands.upgrade() {
                let _ = commands.try_send(Command::AsioPanelClosed);
            }
        })?;
        Ok(json!({ "driver": name, "running": false }))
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
            if self.settings.headphones.enabled {
                self.reconcile_headphones().await;
            }
            self.reconcile_gain_lock().await;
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
        self.reconcile_microphone().await;
        // The microphone may now play to a different endpoint, including the
        // playback source selected for headphones.
        if self.settings.headphones.enabled {
            self.reconcile_headphones().await;
        }
        // And it may now record from a different input.
        self.reconcile_gain_lock().await;
    }

    /// Runs the gain lock on the input the microphone path uses, while the
    /// lock is on and the path is meant to run; stops it otherwise.
    async fn reconcile_gain_lock(&mut self) {
        let endpoint = if self.settings.gain_lock && self.settings.enabled {
            self.gain_lock_endpoint().await
        } else {
            None
        };
        let plan = self
            .gain_lock
            .plan(gain_lock::wanted(&self.settings, endpoint.as_deref()));
        if plan == Plan::Keep {
            return;
        }
        if let Some(lock) = self.gain_lock.stop() {
            // Dropping joins the lock's thread, which unregisters from Windows.
            let _ = Patience::default()
                .run(CLOSE_LIMIT, move || drop(lock))
                .await;
            info!("gain lock stopped");
        }
        if let Plan::Start { device_id, target } = plan {
            match target {
                Some(level) => info!("gain lock holding {:.0}% on {device_id}", level * 100.0),
                None => info!("gain lock holding the current level on {device_id}"),
            }
            self.gain_lock.start(device_id, target);
            if let Some(error) = &self.gain_lock.state().error {
                warn!("gain lock: {error}");
            }
        }
    }

    /// The Windows input the microphone path records from: the running one,
    /// else the saved one, else the Windows default.
    async fn gain_lock_endpoint(&mut self) -> Option<String> {
        if let Some(running) = &self.running
            && !running.info().capture.device_id.is_empty()
        {
            return Some(running.info().capture.device_id.clone());
        }
        if let Some(id) = &self.settings.capture_device_id {
            // A missing input has no level to hold.
            let missing = self.fallbacks.iter().any(|f| f.role == "capture");
            return (!missing).then(|| id.clone());
        }
        self.refresh_defaults().await;
        self.defaults
            .as_ref()
            .and_then(|defaults| defaults.capture.clone())
    }

    fn gain_lock_event(&mut self, generation: u64, event: LockEvent) {
        if let LockEvent::Failed(error) = &event {
            warn!("gain lock: {error}");
        }
        match self.gain_lock.event(generation, event, &mut self.settings) {
            EventEffect::Ignore => {}
            EventEffect::Publish => self.publish_state(),
            EventEffect::PublishSoon => {
                self.gain_lock_publish_at
                    .get_or_insert_with(|| Instant::now() + GAIN_LOCK_PUBLISH_INTERVAL);
            }
            EventEffect::SaveAndPublish => {
                self.save_settings();
                self.publish_state();
            }
        }
    }

    async fn reconcile_microphone(&mut self) {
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
        if self.settings.enabled {
            self.resolve_saved_devices().await;
        }
        let streams = self.running.as_ref().map(|running| MainStreams {
            capture: &running.info().capture.device_id,
            render: &running.info().render.device_id,
            failed: running.has_failed(),
        });
        let mut action = main_action(&self.settings, self.defaults.as_ref(), streams);
        if matches!(action, MainAction::Keep) && self.direct_needs_reopen().await {
            action = MainAction::Restart;
        }
        match action {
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
        if self.settings.capture_device_id.is_none() {
            // To tell whether the default input is safe to use.
            self.refresh_defaults().await;
        }
        if let Some(reason) = self.waiting_for() {
            if self.lifecycle.error.as_deref() != Some(reason.as_str()) {
                warn!("{reason}");
            }
            self.lifecycle.waiting(reason, Instant::now());
            // Loaded now, plugins do not hold audio up when the device is back.
            let removed = self.plugins.sync(&self.settings.chain).await;
            self.plugins.release(removed);
            return;
        }
        self.start().await;
    }

    /// Why audio cannot start yet: a chosen device is missing, or the Windows
    /// default input is yap's own output.
    fn waiting_for(&self) -> Option<String> {
        if let Some(missing) = self.fallbacks.first() {
            return Some(missing.message.clone());
        }
        if self.settings.capture_device_id.is_some() {
            return None;
        }
        let defaults = self.defaults.as_ref()?;
        hears_itself(
            self.devices_seen.as_deref()?,
            defaults.capture.as_deref()?,
            self.settings
                .render_device_id
                .as_deref()
                .or(defaults.render.as_deref())?,
        )
        .then(|| {
            "The Windows default input is the other end of the cable yap plays into, so yap would only hear itself. Choose your microphone.".to_owned()
        })
    }

    /// Finds each saved device in the current device list: by its ID, else by
    /// its name (Windows sometimes re-creates an endpoint under a new ID),
    /// else not at all. A missing input or output is waited for, and never
    /// replaced by another: that would send some other microphone to the
    /// user's calls, or the microphone to their speakers. A stream that still
    /// runs on a device Windows no longer lists (ASIO can) keeps running.
    async fn resolve_saved_devices(&mut self) {
        let settings = &self.settings;
        if settings.capture_device_id.is_none()
            && settings.render_device_id.is_none()
            && settings.monitor_device_id.is_none()
        {
            self.fallbacks.clear();
            return;
        }
        self.refresh_defaults().await;
        // Without a listing, keep what the last one decided.
        let Some(devices) = self.devices_seen.as_ref() else {
            return;
        };
        let (live_capture, live_render) = self
            .running
            .as_ref()
            .filter(|running| !running.has_failed())
            .map(|running| {
                let streams = running.info();
                (
                    streams.capture.device_id.clone(),
                    streams.render.device_id.clone(),
                )
            })
            .unzip();
        let mut fallbacks = Vec::new();
        let mut changed = false;
        let roles = [
            (
                "capture",
                DataFlow::Capture,
                &mut self.settings.capture_device_id,
                &mut self.settings.capture_device_name,
            ),
            (
                "render",
                DataFlow::Render,
                &mut self.settings.render_device_id,
                &mut self.settings.render_device_name,
            ),
            (
                "monitor",
                DataFlow::Render,
                &mut self.settings.monitor_device_id,
                &mut self.settings.monitor_device_name,
            ),
        ];
        for (role, flow, id, name) in roles {
            let Some(saved) = id.as_deref() else { continue };
            let live = match role {
                "capture" => live_capture.as_deref(),
                "render" => live_render.as_deref(),
                _ => None,
            };
            let waits = role != "monitor" && live != Some(saved);
            match reconnect::resolve(devices, flow, saved, name.as_deref()) {
                Resolution::Exact { name: seen } => {
                    if name.as_deref() != Some(seen.as_str()) {
                        *name = Some(seen);
                        changed = true;
                    }
                }
                Resolution::Renamed {
                    id: new,
                    name: seen,
                } => {
                    info!("'{seen}' is back under a new endpoint ID; using it again ({role})");
                    self.replaced_ids.insert(saved.to_owned(), new.clone());
                    *id = Some(new);
                    *name = Some(seen);
                    changed = true;
                }
                Resolution::Ambiguous { count } if waits => {
                    fallbacks.push(DeviceFallback::new(role, name.as_deref(), Some(count)));
                }
                Resolution::Missing if waits => {
                    fallbacks.push(DeviceFallback::new(role, name.as_deref(), None));
                }
                Resolution::Ambiguous { .. } | Resolution::Missing => {}
            }
        }
        if fallbacks != self.fallbacks {
            self.fallbacks = fallbacks;
        }
        if changed {
            self.save_settings();
        }
    }

    /// Keeps what exclusive-mode trials found, so no later start repeats them.
    fn save_trials(&mut self) {
        let found = trials::remembered();
        if found == self.trials_saved {
            return;
        }
        if let Some(path) = &self.trials_path
            && let Ok(text) = serde_json::to_string_pretty(&found)
            && let Err(error) = settings::write_atomically(path, text.as_bytes())
        {
            warn!("could not save {}: {error}", path.display());
        }
        self.trials_saved = found;
    }

    async fn start(&mut self) {
        self.invalidate_defaults();
        let devices = (
            self.settings.capture_device_id.clone(),
            self.settings.render_device_id.clone(),
            self.settings.asio_driver.clone(),
        );
        if self.opening.busy() && self.opened.as_ref() == Some(&devices) {
            self.lifecycle
                .failed(UNANSWERED.to_owned(), None, Instant::now());
            return;
        }
        self.opened = Some(devices);
        if self.settings.monitor_direct && self.settings.monitor_device_id.is_none() {
            self.refresh_defaults().await;
        }
        self.direct_asked = self.direct_monitor();
        let options = self.settings.engine();
        let config = PassthroughConfig {
            chain: self.settings.chain.clone(),
            capture_device: self.settings.capture_device_id.clone(),
            render_device: self.settings.render_device_id.clone(),
            loopback: false,
            input_channels: self.settings.input_channels(),
            low_latency: options.low_latency,
            exclusive_capture: options.exclusive_capture,
            exclusive_render: options.exclusive_render,
            asio: options.asio,
            asio_driver: self.settings.asio_driver.clone(),
            asio_long_buffer: options.asio_long_buffer,
            direct_monitor: self.direct_asked.clone(),
            asio_buffer: self.settings.asio_buffer,
            margin_ms: Some(options.margin_ms),
            cable_delay: match options.cable_delay {
                settings::CableDelay::Estimate => CableDelay::Estimate,
                settings::CableDelay::Measure => CableDelay::Measure,
            },
            gain: db_to_gain(self.settings.gain_db),
            muted: self.quick.muted(self.settings.muted),
        };
        let removed = self.plugins.sync(&self.settings.chain).await;
        self.plugins.release(removed);
        let initial = self.plugins.initial(&self.settings.chain);
        let generation = self.lifecycle.begin_start();
        let failures = self.failures.clone();
        let prefer_exclusive_cable = self.settings.preset() == settings::EnginePreset::Auto;
        // Opening endpoints blocks on COM and the audio service; the plugin
        // nodes are created there too, once the sample rate is known.
        let opening = self.opening.clone();
        let started = opening
            .run(OPEN_LIMIT, move || {
                Passthrough::start_with_cable_preference(
                    config,
                    prefer_exclusive_cable,
                    move |error| {
                        let _ = failures.send((generation, error));
                    },
                    initial,
                )
            })
            .await
            .unwrap_or_else(|_| Err(AudioError::new(UNANSWERED)));
        self.save_trials();

        match started {
            Ok(running) => {
                self.quick
                    .running(running.mute_switch(), self.settings.muted);
                self.plugins
                    .started(&self.settings.chain, running.info().sample_rate)
                    .await;
                let streams = running.info();
                info!(
                    "audio running: '{}' -> '{}' at {} Hz, periods {}/{} frames",
                    streams.capture.device_name,
                    streams.render.device_name,
                    streams.sample_rate,
                    streams.capture.period_frames,
                    streams.render.period_frames
                );
                running.set_monitor_tap(self.settings.monitor_tap);
                self.running = Some(running);
                self.lifecycle.started(generation, Instant::now());
                self.reconcile_monitor().await;
            }
            Err(error) => {
                self.plugins.stopped();
                let message = error.to_string();
                if self.lifecycle.error.as_deref() != Some(message.as_str()) {
                    warn!("audio could not start: {message}");
                }
                self.lifecycle.failed(message, None, Instant::now());
            }
        }
    }

    fn invalidate_defaults(&mut self) {
        self.defaults = None;
        self.devices_seen = None;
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
                self.devices_seen = Some(devices);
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

    async fn sound_check_request(
        &mut self,
        request: SoundCheckRequest,
    ) -> Result<SoundCheckState, String> {
        let bus = micchain_core::mix::Bus::get();
        match request {
            SoundCheckRequest::Start(seconds) => {
                if self.running.is_none() {
                    return Err("start audio to run a sound check".to_owned());
                }
                bus.start_check(seconds)?;
                self.sound_check.started();
                info!("sound check: recording {seconds} s");
            }
            SoundCheckRequest::Stop => {
                if bus.check().phase.is_active() {
                    bus.stop_check()?;
                }
                self.sound_check.stopped();
                self.lifecycle.force_monitor(false);
                if self.running.is_some() {
                    self.reconcile_monitor().await;
                }
            }
            SoundCheckRequest::State => {}
        }
        Ok(self.sound_check.state(&bus.check()))
    }

    /// Moves a sound check along: turns a monitor on for its playback when
    /// the user has none, plays the take once it can, and turns that monitor
    /// off again when the take is done.
    async fn tick_sound_check(&mut self) {
        let bus = micchain_core::mix::Bus::get();
        let status = bus.check();
        if !self.sound_check.is_live(&status) && !self.sound_check.wants_monitor() {
            return;
        }
        if status.phase == micchain_core::sound_check::Phase::Recorded
            && self.sound_check.is_live(&status)
        {
            self.lifecycle.force_monitor(true);
            self.reconcile_monitor().await;
        }
        let Some(running) = &self.running else { return };
        let render = &running.info().render;
        let monitor = running.monitor_info().map(|info| sound_check::MonitorView {
            name: &info.device_name,
            ready: !running.monitor_failed(),
            into_cable: info.device_id == render.device_id && render.cable_recording.is_some(),
        });
        match self.sound_check.step(&status, monitor, Instant::now()) {
            sound_check::Step::Nothing => {}
            sound_check::Step::Play => {
                if let Err(error) = bus.play_check() {
                    warn!("sound check: {error}");
                }
            }
            sound_check::Step::Stop(reason) => {
                info!("sound check stopped: {reason}");
                let _ = bus.stop_check();
                self.sound_check.failed(reason);
            }
        }
        self.lifecycle
            .force_monitor(self.sound_check.wants_monitor());
    }

    /// The headphones the monitor should reach through the input's driver.
    fn direct_monitor(&self) -> Option<String> {
        let default = self.defaults.as_ref().and_then(|ids| ids.render.as_deref());
        self.settings.direct_monitor(default).map(str::to_owned)
    }

    /// Whether the running input has to be opened again to reach other
    /// headphones, or to let go of its outputs. Turning the monitor off
    /// doesn't: that would interrupt the microphone each time.
    async fn direct_needs_reopen(&mut self) -> bool {
        let on_asio = |running: &Passthrough| running.info().capture.asio_driver.is_some();
        if !self.running.as_ref().is_some_and(on_asio) {
            return false;
        }
        if !self.settings.monitor_direct {
            return self.direct_asked.is_some();
        }
        if self.settings.monitor_enabled && self.settings.monitor_device_id.is_none() {
            self.refresh_defaults().await;
        }
        let wanted = self.direct_monitor();
        wanted.is_some() && wanted != self.direct_asked
    }

    /// Keeps the monitor on the input's own driver while it should and can be
    /// there. `false` leaves it to Windows.
    fn reconcile_direct_monitor(&mut self) -> bool {
        let default = self.defaults.as_ref().and_then(|ids| ids.render.as_deref());
        let wanted = self.settings.direct_monitor(default);
        let gain = db_to_gain(self.settings.gain_db);
        let Some(running) = &mut self.running else {
            return false;
        };
        let direct = &running.info().capture.direct;
        let attached = running
            .monitor_info()
            .is_some_and(|info| info.asio_driver.is_some());
        // The same sound from the main output would double it.
        let doubled =
            !self.settings.muted && wanted == Some(running.info().render.device_id.as_str());
        if wanted.is_none()
            || direct.as_ref().map(|direct| direct.device_id.as_str()) != wanted
            || doubled
        {
            if attached {
                self.stop_monitor();
            }
            return false;
        }
        if attached {
            return true;
        }
        self.lifecycle.monitor_detached();
        match running.attach_direct_monitor(gain) {
            Ok(()) => {
                self.lifecycle.clear_monitor_error();
                true
            }
            Err(error) => {
                warn!("the monitor could not play through the interface: {error}");
                false
            }
        }
    }

    async fn reconcile_monitor(&mut self) {
        if self.settings.enabled
            && self.lifecycle.monitor_wanted(&self.settings)
            && self.settings.monitor_device_id.is_none()
            && let Some(running) = &self.running
        {
            if running.monitor_failed() {
                self.invalidate_defaults();
            }
            self.refresh_defaults().await;
        }
        if self.reconcile_direct_monitor() {
            return;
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
        let endpoint = match self.lifecycle.monitor_action_through(
            &self.settings,
            self.defaults.as_ref(),
            main_render,
            attached,
            self.headphones.monitor_redirect(),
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
        let opener = self.running.as_ref().unwrap().output_opener();
        let opened =
            if self.monitor_opening.busy() && self.monitor_opened.as_ref() == Some(&endpoint) {
                Err(AudioError::new(UNANSWERED))
            } else {
                self.monitor_opened = Some(endpoint.clone());
                let device = endpoint.clone();
                self.monitor_opening
                    .run(OUTPUT_LIMIT, move || {
                        opener.monitor(device.as_deref(), gain)
                    })
                    .await
                    .unwrap_or_else(|_| Err(AudioError::new(UNANSWERED)))
            };
        let now = Instant::now();
        let running = self.running.as_mut().unwrap();
        match opened.and_then(|opened| running.install_monitor(opened)) {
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
        self.level_check
            .abandon("Audio stopped before the check finished.");
        self.voice.audio_stopped();
        self.sound_check.stopped();
        self.lifecycle.force_monitor(false);
        self.stop_monitor();
        self.mix_outputs.stopped(&self.channels);
        self.lifecycle.stopped();
        self.meters.publish(None);
        self.analysis.publish(None);
        self.mixer_analysis.publish(None);
        if let Some(running) = self.running.take() {
            self.quick.stopped();
            // Dropping joins the stream threads, which can take a moment.
            let closing = Patience::default();
            let closed = closing.run(CLOSE_LIMIT, move || drop(running)).await;
            self.plugins.stopped();
            match closed {
                Err(GaveUp::TooSlow) => warn!("a device does not close; going on without it"),
                _ => info!("audio stopped"),
            }
        }
    }
}

/// Whether a running input has to be reopened to take `channels`. A Windows
/// endpoint always has all its channels open, so it switches live. An ASIO
/// input opens the endpoint's channels, so one beyond them needs a reopen; a
/// driver without it then falls back to Windows, which has it.
fn needs_reopen(capture: &StreamInfo, channels: InputChannels) -> bool {
    capture.asio_driver.is_some()
        && matches!(channels, InputChannels::Single(channel) if channel >= capture.channels)
}

/// Whether recording from `capture` while playing into `render` would feed
/// yap its own output: they are the two sides of one virtual cable.
fn hears_itself(devices: &[AudioDevice], capture: &str, render: &str) -> bool {
    let recordings: Vec<_> = devices
        .iter()
        .filter(|device| device.flow == DataFlow::Capture)
        .map(|device| (device.id.clone(), device.name.clone()))
        .collect();
    devices
        .iter()
        .find(|device| device.flow == DataFlow::Render && device.id == render)
        .and_then(|cable| micchain_core::cable::recording_side(&cable.name, &recordings))
        == Some(capture)
}

fn default_id(devices: &[AudioDevice], flow: DataFlow) -> Option<String> {
    devices
        .iter()
        .find(|device| device.flow == flow && device.is_default)
        .map(|device| device.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(channels: u16, asio: bool) -> StreamInfo {
        StreamInfo {
            device_id: "{evo8}".into(),
            device_name: "Mic | Line 1/2 (Audient EVO8)".into(),
            sample_rate: 48_000,
            channels,
            period_frames: 128,
            buffer_frames: 256,
            stream_latency_ms: 3.0,
            native_format: true,
            exclusive: false,
            asio_driver: asio.then(|| "Audient USB Audio ASIO Driver".into()),
            asio_fallback: None,
            asio_tried: None,
            asio_buffer: None,
            exclusive_fallback: None,
            direct: None,
            direct_refused: None,
            cable_recording: None,
        }
    }

    #[test]
    fn only_the_other_end_of_the_cable_is_yaps_own_sound() {
        let device = |id: &str, name: &str, flow| AudioDevice {
            id: id.into(),
            name: name.into(),
            flow,
            is_default: false,
            is_default_communications: false,
            mix_format: None,
            shared_period: None,
        };
        let devices = [
            device("mic", "Microphone (EVO8)", DataFlow::Capture),
            device(
                "steam-mic",
                "Microphone (Steam Streaming Microphone)",
                DataFlow::Capture,
            ),
            device(
                "steam",
                "Speakers (Steam Streaming Microphone)",
                DataFlow::Render,
            ),
            device("speakers", "Speakers (EVO8)", DataFlow::Render),
        ];
        assert!(hears_itself(&devices, "steam-mic", "steam"));
        assert!(!hears_itself(&devices, "mic", "steam"));
        assert!(!hears_itself(&devices, "steam-mic", "speakers"));
        assert!(!hears_itself(&devices, "steam-mic", "gone"));
    }

    #[test]
    fn input_channels_switch_live_unless_asio_lacks_the_channel() {
        for channels in [
            InputChannels::Single(0),
            InputChannels::Single(1),
            InputChannels::Mix,
            InputChannels::Stereo,
        ] {
            assert!(!needs_reopen(&input(2, true), channels), "{channels:?}");
            assert!(!needs_reopen(&input(2, false), channels), "{channels:?}");
        }
        // ASIO opened two inputs; a third needs the driver opened wider.
        assert!(needs_reopen(&input(2, true), InputChannels::Single(2)));
        // A Windows endpoint has every channel it will ever have open.
        assert!(!needs_reopen(&input(1, false), InputChannels::Single(1)));
    }
}
