//! Named-pipe control server.
//!
//! This is the control plane only: it never runs on, blocks, or allocates for
//! the real-time audio threads. Audio stays inside the engine process.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use micchain_core::devices::{AudioDevice, DeviceError, DeviceService};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::{Notify, broadcast, mpsc};

use crate::audio::{self, AudioControllerConfig, AudioHandle, SoundCheckRequest, VoiceRequest};
use crate::hotkeys::{self, Hotkey, HotkeyEvent, Hotkeys};
use crate::info;
use crate::pipe::PipeSecurity;
use crate::protocol::{
    MAX_LINE_BYTES, Outgoing, PROTOCOL_VERSION, Request, error_code, event, method,
};
use crate::settings::{AudioSettingsPatch, HeadphoneSettingsPatch};

/// Windows reports one logical device change as a burst of callbacks; wait for
/// the burst to settle before re-listing.
const DEVICE_CHANGE_SETTLE: Duration = Duration::from_millis(150);

/// With `exit_when_idle`, how long to wait for the first client before giving up.
const FIRST_CLIENT_TIMEOUT: Duration = Duration::from_secs(30);

/// How many requests of one client may wait for their turn.
const READ_AHEAD: usize = 64;

/// How long putting apps back on their own outputs may hold up the exit.
const RESTORE_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub pipe_name: String,
    /// Exit when there is nothing left to do: no client is connected and the
    /// microphone path is not enabled. Without this the engine runs until it
    /// is told to stop.
    pub exit_when_idle: bool,
    /// Where settings are kept, or `None` to keep them in memory only.
    pub settings_path: Option<PathBuf>,
    /// Engine executable that checks plugins in a disposable process before
    /// they load, or `None` to skip the check.
    pub plugin_probe: Option<PathBuf>,
}

struct Shared {
    devices: Arc<DeviceService>,
    audio: AudioHandle,
    /// Pre-serialized event lines, fanned out to every connected client.
    events: broadcast::Sender<Arc<str>>,
    clients: AtomicUsize,
    idle: Notify,
    /// Signalled by the `engine.shutdown` request.
    shutdown: Notify,
    exit_when_idle: bool,
    sounds: Arc<crate::sounds::Sounds>,
    apps: Arc<crate::sounds::AppAudio>,
    channels: Arc<crate::channels::Channels>,
    hotkeys: Arc<Hotkeys>,
    eq_scope: std::sync::Mutex<micchain_core::eq_scope::EqScope>,
    /// Devices changed, here or in Windows: apps may be heard elsewhere now.
    look_again: Arc<Notify>,
}

pub struct Server {
    config: ServerConfig,
    security: PipeSecurity,
    listener: NamedPipeServer,
    shared: Arc<Shared>,
    device_changes: Arc<Notify>,
}

impl Server {
    /// Claims the pipe name, starts device monitoring, and brings the
    /// microphone path up if the settings say it was enabled. Must be called
    /// from inside a Tokio runtime.
    ///
    /// Fails with `PermissionDenied` when another process already owns the pipe
    /// name, which in practice means an engine is already running.
    pub fn bind(config: ServerConfig) -> io::Result<Self> {
        let security = PipeSecurity::current_user_only()?;
        let listener = security.create_instance(&config.pipe_name, true)?;

        // Two listeners care about device changes, and a `Notify` wakes one.
        let device_changes = Arc::new(Notify::new());
        let audio_device_changes = Arc::new(Notify::new());
        let devices = {
            let device_changes = Arc::clone(&device_changes);
            let audio_device_changes = Arc::clone(&audio_device_changes);
            DeviceService::start(move || {
                device_changes.notify_one();
                audio_device_changes.notify_one();
            })
            .map_err(io::Error::other)?
        };
        let devices = Arc::new(devices);

        let (events, _) = broadcast::channel(64);
        let meters = crate::meters::MeterMemory::create(&security)?;
        let analysis = crate::meters::AnalysisMemory::create(&security)?;
        let headphone_analysis = crate::meters::AnalysisMemory::create(&security)?;
        let mixer_analysis = crate::meters::AnalysisMemory::create(&security)?;
        // The user's mixes are kept with the channels; the audio controller
        // opens their outputs while the microphone path runs.
        let channels = Arc::new(crate::channels::Channels::open(
            config
                .settings_path
                .as_ref()
                .and_then(|path| path.parent())
                .map(|folder| folder.join("channels.json")),
        ));
        let audio = audio::spawn(AudioControllerConfig {
            channels: Arc::clone(&channels),
            meters,
            analysis,
            headphone_analysis,
            mixer_analysis,
            devices: Arc::clone(&devices),
            device_changes: audio_device_changes,
            events: events.clone(),
            settings_path: config.settings_path.clone(),
            plugin_probe: config.plugin_probe.clone(),
        })?;

        let (hotkey_used, mut hotkeys_used) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            devices,
            audio,
            events,
            clients: AtomicUsize::new(0),
            idle: Notify::new(),
            shutdown: Notify::new(),
            exit_when_idle: config.exit_when_idle,
            sounds: Arc::new(crate::sounds::Sounds::default()),
            eq_scope: std::sync::Mutex::default(),
            look_again: Arc::default(),
            apps: Arc::new(crate::sounds::AppAudio::open(
                config
                    .settings_path
                    .as_ref()
                    .and_then(|path| path.parent())
                    .map(|folder| folder.join("app-audio.json")),
                crate::app_output::AppOutput::open(
                    config
                        .settings_path
                        .as_ref()
                        .and_then(|path| path.parent())
                        .map(|folder| folder.join("app-output.json")),
                    config.plugin_probe.clone().map(|engine| {
                        Box::new(crate::app_output::ChildMover { engine })
                            as Box<dyn crate::app_output::Mover>
                    }),
                ),
            )),
            channels,
            hotkeys: Arc::new(Hotkeys::start(move |used| {
                let _ = hotkey_used.send(used);
            })),
        });
        {
            // One after another, so push to talk ends after it began. Weak, so
            // the hotkeys end with the server.
            let shared = Arc::downgrade(&shared);
            tokio::spawn(async move {
                while let Some(used) = hotkeys_used.recv().await {
                    let Some(shared) = shared.upgrade() else {
                        break;
                    };
                    use_hotkey(&shared, used).await;
                }
            });
        }
        crate::app_strips::merge(&shared.channels, &shared.apps);
        crate::app_strips::separate(&shared.channels, &shared.apps, true);
        // Routed apps and the second input follow the microphone path: their
        // captures start once audio runs (at its rate) and once the app or
        // device is there, and stop with them. Channel chains follow its rate.
        // Apps taken off the speakers follow their captures, and need to
        // know which outputs are heard. What an app plays where yap is heard
        // too is held back (see `once`).
        {
            let moved = Arc::clone(&shared.look_again);
            let apps = Arc::clone(&shared.apps);
            let channels = Arc::clone(&shared.channels);
            let audio = shared.audio.clone();
            let devices = Arc::clone(&shared.devices);
            let sounds = Arc::clone(&shared.sounds);
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_millis(1500)) => {}
                        () = moved.notified() => {}
                    }
                    let look = matters_where_apps_play(&channels, &apps);
                    let state = if look || apps.output().active() {
                        audio.state().await
                    } else {
                        None
                    };
                    let apps = Arc::clone(&apps);
                    let channels = Arc::clone(&channels);
                    let devices = Arc::clone(&devices);
                    let sounds = Arc::clone(&sounds);
                    let _ = tokio::task::spawn_blocking(move || {
                        sounds.tidy();
                        if apps.output().active()
                            && let Some(state) = &state
                            && let Ok(list) = devices.recent()
                        {
                            let context = output_context(&list, state, &channels.mixes());
                            apps.output().set_context(context);
                        }
                        if look && let Some(state) = &state {
                            crate::once::look(
                                &channels,
                                &apps,
                                state,
                                &devices.recent().unwrap_or_default(),
                            );
                        }
                        crate::app_strips::merge(&channels, &apps);
                        apps.reconcile();
                        channels.reconcile();
                    })
                    .await;
                }
            });
        }

        Ok(Self {
            config,
            security,
            listener,
            shared,
            device_changes,
        })
    }

    /// The audio controller, for in-process controls such as the tray menu.
    pub fn audio(&self) -> AudioHandle {
        self.shared.audio.clone()
    }

    pub fn devices(&self) -> Arc<DeviceService> {
        Arc::clone(&self.shared.devices)
    }

    /// Every event line sent to clients (state and device changes), so
    /// in-process views can follow along.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.shared.events.subscribe()
    }

    /// Serves clients until `shutdown` completes, a client sends
    /// `engine.shutdown`, or, with `exit_when_idle`, nothing is left to do.
    /// Audio is stopped cleanly before this returns.
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> io::Result<()> {
        let Self {
            config,
            security,
            mut listener,
            shared,
            device_changes,
        } = self;

        let watcher = tokio::spawn(watch_devices(Arc::clone(&shared), device_changes));
        let result = accept_loop(&config, &security, &mut listener, &shared, shutdown).await;
        watcher.abort();
        shared.audio.shutdown().await;
        // Apps yap took off the speakers go back before it exits.
        let apps = Arc::clone(&shared.apps);
        let restore = tokio::task::spawn_blocking(move || apps.restore_outputs());
        let _ = tokio::time::timeout(RESTORE_LIMIT, restore).await;
        result
    }
}

async fn accept_loop(
    config: &ServerConfig,
    security: &PipeSecurity,
    listener: &mut NamedPipeServer,
    shared: &Arc<Shared>,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    tokio::pin!(shutdown);
    let first_client_deadline = tokio::time::sleep(FIRST_CLIENT_TIMEOUT);
    tokio::pin!(first_client_deadline);
    let mut waiting_for_first_client = config.exit_when_idle;
    let mut audio_enabled = shared.audio.enabled();

    loop {
        let nothing_to_do = |audio_enabled: &tokio::sync::watch::Receiver<bool>| {
            shared.clients.load(Ordering::SeqCst) == 0 && !*audio_enabled.borrow()
        };

        tokio::select! {
            connected = listener.connect() => {
                connected?;
                // Stand up the next instance before handing this one off so a
                // second client never sees the pipe as missing.
                let next = security.create_instance(&config.pipe_name, false)?;
                let pipe = std::mem::replace(listener, next);
                waiting_for_first_client = false;
                shared.clients.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(serve_client(pipe, Arc::clone(shared)));
            }
            () = shared.idle.notified(), if config.exit_when_idle => {
                if nothing_to_do(&audio_enabled) {
                    info!("no clients and audio is off; exiting");
                    return Ok(());
                }
            }
            changed = audio_enabled.changed(), if config.exit_when_idle => {
                if changed.is_err() || (!waiting_for_first_client && nothing_to_do(&audio_enabled)) {
                    return Ok(());
                }
            }
            () = &mut first_client_deadline, if waiting_for_first_client => {
                waiting_for_first_client = false;
                if nothing_to_do(&audio_enabled) {
                    info!("no client connected; exiting");
                    return Ok(());
                }
            }
            () = shared.shutdown.notified() => {
                info!("shutdown requested by a client");
                return Ok(());
            }
            () = &mut shutdown => return Ok(()),
        }
    }
}

/// Does what a hotkey is for, the way the app would, so clients see the result
/// through the usual events.
async fn use_hotkey(shared: &Arc<Shared>, used: HotkeyEvent) {
    let audio = &shared.audio;
    let configure = |patch: AudioSettingsPatch| async move {
        audio
            .configure(patch)
            .await
            .map_or(Ok(()), |done| done.map(|_| ()))
    };
    let mute = |muted: bool| {
        configure(AudioSettingsPatch {
            muted: Some(muted),
            ..Default::default()
        })
    };
    let hotkey = match used {
        HotkeyEvent::Released => {
            if let Err(error) = mute(true).await {
                crate::warn!("hotkey: {error}");
            }
            return;
        }
        HotkeyEvent::Pressed(hotkey) => hotkey,
    };
    let Some(state) = audio.state().await else {
        return;
    };
    let settings = state.settings;
    let result = match hotkey.action.as_str() {
        hotkeys::PUSH_TO_TALK => mute(false).await,
        "mute" => mute(!settings.muted).await,
        "monitor" => {
            configure(AudioSettingsPatch {
                monitor_enabled: Some(!settings.monitor_enabled),
                ..Default::default()
            })
            .await
        }
        "bypass" => {
            let mut chain = settings.chain;
            chain.bypassed = !chain.bypassed;
            audio
                .set_chain(chain)
                .await
                .map_or(Ok(()), |done| done.map(|_| ()))
        }
        "headphones" => audio
            .configure_headphones(HeadphoneSettingsPatch {
                enabled: Some(!settings.headphones.enabled),
                ..Default::default()
            })
            .await
            .map_or(Ok(()), |done| done.map(|_| ())),
        "stopSounds" => shared.sounds.stop(None),
        _ => match hotkey.sound {
            Some(sound) => {
                let sounds = Arc::clone(&shared.sounds);
                // Reading a long file takes a moment.
                tokio::task::spawn_blocking(move || {
                    if sounds
                        .playing()
                        .iter()
                        .any(|playing| playing.id == sound.id)
                    {
                        return sounds.stop(Some(&sound.id));
                    }
                    let path = std::path::Path::new(&sound.path);
                    sounds.play(&sound.id, path, sound.start_ms, sound.end_ms, sound.gain)
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
            }
            None => Err(format!("nothing to do for \"{}\"", hotkey.action)),
        },
    };
    if let Err(error) = &result {
        crate::warn!("hotkey: {error}");
    }
    let line = Outgoing::event(
        event::HOTKEY,
        json!({ "action": hotkey.action, "error": result.err() }),
    )
    .to_line();
    let _ = shared.events.send(line.into());
}

/// Pushes a fresh device list to every client whenever Windows reports a change.
async fn watch_devices(shared: Arc<Shared>, changes: Arc<Notify>) {
    loop {
        changes.notified().await;
        loop {
            tokio::select! {
                () = changes.notified() => {}
                () = tokio::time::sleep(DEVICE_CHANGE_SETTLE) => break,
            }
        }

        shared.look_again.notify_one();
        if shared.events.receiver_count() == 0 {
            continue;
        }
        match list_devices(&shared).await {
            Ok(devices) => {
                let line = Outgoing::event(event::DEVICES_CHANGED, json!({ "devices": devices }))
                    .to_line();
                let _ = shared.events.send(line.into());
            }
            Err(error) => crate::warn!("device change: failed to list devices: {error}"),
        }
    }
}

/// Whether an app is shared and up in a mix while audio runs. Only then does
/// yap ask Windows where the apps play.
fn matters_where_apps_play(
    channels: &crate::channels::Channels,
    apps: &crate::sounds::AppAudio,
) -> bool {
    micchain_core::mix::Bus::get().rate().is_some() && apps.any_shared() && channels.any_app_up()
}

async fn list_devices(shared: &Shared) -> Result<Vec<AudioDevice>, DeviceError> {
    let devices = Arc::clone(&shared.devices);
    // The listing blocks on COM calls; keep it off the async thread.
    tokio::task::spawn_blocking(move || devices.list())
        .await
        .expect("device listing does not panic")
}

async fn serve_client(pipe: NamedPipeServer, shared: Arc<Shared>) {
    let (reader, mut writer) = tokio::io::split(pipe);
    let (outbox, mut outgoing) = mpsc::channel::<Arc<str>>(64);

    // Single writer, so responses and events never interleave mid-line.
    let writer_task = tokio::spawn(async move {
        while let Some(line) = outgoing.recv().await {
            if writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });

    let event_task = {
        let mut events = shared.events.subscribe();
        let outbox = outbox.clone();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(line) => {
                        if outbox.send(line).await.is_err() {
                            break;
                        }
                    }
                    // A slow client missed some events. Every event carries full
                    // state, so the next one brings it back up to date.
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    };

    // Requests are answered one after another, and one may take a while. They
    // are read ahead of that, so a request to mute counts from when it comes.
    let (requests, mut waiting) = mpsc::channel::<Vec<u8>>(READ_AHEAD);
    let read_task = {
        let shared = Arc::clone(&shared);
        let mut reader = BufReader::new(reader);
        tokio::spawn(async move {
            let mut line = Vec::new();
            // A read error is how a named pipe reports that the client went away.
            while let Ok(true) = read_line(&mut reader, &mut line, MAX_LINE_BYTES).await {
                if line.trim_ascii().is_empty() {
                    continue;
                }
                let line = std::mem::take(&mut line);
                mute_early(&shared, &line);
                if requests.send(line).await.is_err() {
                    break;
                }
            }
        })
    };
    let mut shutdown_requested = false;
    while let Some(line) = waiting.recv().await {
        let (reply, then) = dispatch(&shared, line.trim_ascii()).await;
        if outbox.send(reply.to_line().into()).await.is_err() {
            break;
        }
        if then == AfterReply::ShutDown {
            shutdown_requested = true;
            break;
        }
    }

    read_task.abort();
    let _ = read_task.await;
    // Dropping the last sender lets the writer flush what is queued and end.
    event_task.abort();
    let _ = event_task.await;
    drop(outbox);
    let _ = writer_task.await;

    if shutdown_requested {
        // Only now, so the client has its reply before the engine goes away.
        shared.shutdown.notify_one();
    }
    if shared.clients.fetch_sub(1, Ordering::SeqCst) == 1 && shared.exit_when_idle {
        shared.idle.notify_one();
    }
}

/// Mutes or unmutes if `line` is a request for that, before its turn.
fn mute_early(shared: &Shared, line: &[u8]) {
    const MUTED: &[u8] = b"\"muted\"";
    if !line.windows(MUTED.len()).any(|text| text == MUTED) {
        return;
    }
    if let Ok(request) = serde_json::from_slice::<Request>(line)
        && request.method == method::AUDIO_CONFIGURE
        && let Ok(patch) = serde_json::from_value::<AudioSettingsPatch>(request.params)
    {
        shared.audio.mute_early(&patch);
    }
}

/// Reads one `\n`-terminated line into `line` (without the terminator).
/// Returns `Ok(false)` at end of stream and an error for oversized lines.
async fn read_line<R>(reader: &mut R, line: &mut Vec<u8>, limit: usize) -> io::Result<bool>
where
    R: AsyncBufRead + Unpin,
{
    line.clear();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(false);
        }
        let newline = available.iter().position(|&byte| byte == b'\n');
        let taken = newline.unwrap_or(available.len());
        if taken > limit - line.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request line exceeds the protocol limit",
            ));
        }
        line.extend_from_slice(&available[..taken]);
        reader.consume(taken + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(true);
        }
    }
}

/// Reads a `voice.*` request, and the file behind `voice.open`.
async fn voice_request(method: &str, params: &Value) -> Result<VoiceRequest, String> {
    fn param<T: serde::de::DeserializeOwned>(params: &Value, name: &str) -> Result<T, String> {
        serde_json::from_value(params.get(name).cloned().unwrap_or_default())
            .map_err(|error| format!("\"{name}\": {error}"))
    }
    Ok(match method {
        "voice.record" => {
            let seconds: Option<f32> = param(params, "seconds")?;
            let seconds = seconds.unwrap_or(audio::VOICE_SECONDS);
            if !seconds.is_finite() || seconds <= 0.0 {
                return Err("\"seconds\" must be a positive number".to_owned());
            }
            VoiceRequest::Record(seconds)
        }
        "voice.open" => {
            let path: PathBuf = param(params, "path")?;
            tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
                let (rate, stereo) = crate::sounds::read_wav(&bytes)?;
                Ok::<_, String>(VoiceRequest::Open(yap_voice::Clip { rate, stereo }))
            })
            .await
            .map_err(|error| error.to_string())??
        }
        "voice.suggest" => {
            VoiceRequest::Suggest(param(params, "goal")?, param(params, "strength")?)
        }
        "voice.play" => VoiceRequest::Play(param(params, "tuned")?),
        "voice.compare" => VoiceRequest::Compare(param(params, "tuned")?),
        "voice.stop" => VoiceRequest::Stop,
        "voice.forget" => VoiceRequest::Forget,
        _ => VoiceRequest::State,
    })
}

#[cfg(test)]
#[tokio::test]
async fn request_limit_counts_bytes_before_the_newline() {
    const LIMIT: usize = 64 * 1024;
    let mut data = vec![b' '; LIMIT];
    data.extend_from_slice(b"\n{}\n");
    let mut line = Vec::new();
    let mut reader = BufReader::new(data.as_slice());
    assert!(read_line(&mut reader, &mut line, LIMIT).await.unwrap());
    assert_eq!(line.len(), LIMIT);
    assert!(read_line(&mut reader, &mut line, LIMIT).await.unwrap());
    assert_eq!(line, b"{}");
    data[LIMIT] = b' ';
    for extra in [&data[..LIMIT + 1], &data[..]] {
        let error = read_line(&mut BufReader::new(extra), &mut line, LIMIT)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(line.len() <= LIMIT);
    }
}

#[derive(PartialEq, Eq)]
enum AfterReply {
    Continue,
    ShutDown,
}

async fn dispatch(shared: &Shared, text: &[u8]) -> (Outgoing, AfterReply) {
    let request: Request = match serde_json::from_slice(text) {
        Ok(request) => request,
        Err(error) => {
            return (
                Outgoing::error(None, error_code::INVALID_REQUEST, error.to_string()),
                AfterReply::Continue,
            );
        }
    };
    let id = request.id;
    let stopping = || {
        Outgoing::error(
            Some(id),
            error_code::ENGINE_STOPPING,
            "the engine is shutting down",
        )
    };
    // Every audio request answers with the resulting state.
    let audio_state = |state: Option<audio::AudioState>| match state {
        Some(state) => Outgoing::result(id, json!(state)),
        None => stopping(),
    };

    let reply = match request.method.as_str() {
        method::ENGINE_HELLO => Outgoing::result(
            id,
            json!({
                "engine": "yap-engine",
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
                "pid": std::process::id(),
                "capabilities": ["chain.v1", "meters.shared.v1", "presets.v1", "presets.manage.v1", "presets.large.v1", "monitor.v1", "plugins.factory.v1", "plugins.vst3.v1", "plugins.quarantine.v1", "audio.engine.v1", "plugins.compat.v1", "diagnostics.v1", "cable.check.v1", "level.check.v1", "asio.choice.v1", "analysis.v1", "soundboard.v1", "apps.audio.v1", "headphones.v1", "audio.inputChannels.v1", "chain.noiseSuppression.v1", "audio.gainLock.v1", "soundCheck.v1", "channels.v1", "channels.listen.v1", "audio.delay.v1", "chain.voiceGate.v1", "audio.monitorTap.v1", "audio.monitorDirect.v1", "chain.noiseSuppression.inline.v1", "asio.buffer.v1", "mixes.v1", "mixes.user.v1", "apps.output.v1", "chain.noiseSuppression.highQuality.v1", "hotkeys.v1", "apps.channels.v1", "cables.v1", "routing.v1", "eq.scope.v1", "eq.placement.v1", "tune.v1", "voice.tune.v1"],
            }),
        ),
        method::ENGINE_SHUTDOWN => {
            return (Outgoing::result(id, json!({})), AfterReply::ShutDown);
        }
        method::DEVICES_LIST => match list_devices(shared).await {
            Ok(devices) => Outgoing::result(id, json!({ "devices": devices })),
            Err(error) => Outgoing::error(Some(id), error_code::DEVICE_ERROR, error.to_string()),
        },
        "meters.open" => Outgoing::result(id, json!(shared.audio.meters())),
        "analysis.open" => Outgoing::result(id, json!(shared.audio.analysis())),
        "headphones.analysis" => Outgoing::result(id, json!(shared.audio.headphone_analysis())),
        "channels.analysis" => Outgoing::result(id, json!(shared.audio.mixer_analysis())),
        "chain.set" => {
            match serde_json::from_value::<micchain_core::chain::ChainConfig>(request.params) {
                Err(error) => {
                    Outgoing::error(Some(id), error_code::INVALID_PARAMS, error.to_string())
                }
                Ok(chain) => match shared.audio.set_chain(chain).await {
                    Some(Ok(state)) => Outgoing::result(id, json!(state)),
                    Some(Err(error)) => {
                        Outgoing::error(Some(id), error_code::INVALID_PARAMS, error)
                    }
                    None => stopping(),
                },
            }
        }
        "headphones.setChain" => {
            match serde_json::from_value::<micchain_core::chain::ChainConfig>(request.params) {
                Err(error) => {
                    Outgoing::error(Some(id), error_code::INVALID_PARAMS, error.to_string())
                }
                Ok(chain) => match shared.audio.set_headphone_chain(chain).await {
                    Some(Ok(state)) => Outgoing::result(id, json!(state)),
                    Some(Err(error)) => {
                        Outgoing::error(Some(id), error_code::INVALID_PARAMS, error)
                    }
                    None => stopping(),
                },
            }
        }
        "headphones.configure" => {
            let params = match request.params {
                Value::Null => json!({}),
                params => params,
            };
            match serde_json::from_value::<crate::settings::HeadphoneSettingsPatch>(params) {
                Err(error) => {
                    Outgoing::error(Some(id), error_code::INVALID_PARAMS, error.to_string())
                }
                Ok(patch) => {
                    let elsewhere = patch.enabled.is_some()
                        || patch.source_device_id.is_some()
                        || patch.output_device_id.is_some();
                    let done = shared.audio.configure_headphones(patch).await;
                    if elsewhere {
                        shared.look_again.notify_one();
                    }
                    match done {
                        Some(Ok(state)) => Outgoing::result(id, json!(state)),
                        Some(Err(message)) => {
                            Outgoing::error(Some(id), error_code::INVALID_PARAMS, message)
                        }
                        None => stopping(),
                    }
                }
            }
        }
        "presets.list" | "presets.save" | "presets.load" | "presets.export" | "presets.import"
        | "presets.delete" => {
            use crate::audio::PresetCommand;
            let name = request
                .params
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let text = request.params.get("json").and_then(Value::as_str);
            let command = match request.method.as_str() {
                "presets.list" => Some(PresetCommand::List),
                "presets.save" => name.map(PresetCommand::Save),
                "presets.load" => name.map(PresetCommand::Load),
                "presets.export" => name.map(PresetCommand::Export),
                "presets.delete" => name.map(PresetCommand::Delete),
                _ => text.map(|s| PresetCommand::Import(s.to_owned())),
            };
            match command {
                None => Outgoing::error(
                    Some(id),
                    error_code::INVALID_PARAMS,
                    "expected a name or JSON document",
                ),
                Some(command) => match shared.audio.preset(command).await {
                    Some(Ok(result)) => Outgoing::result(id, result),
                    Some(Err(error)) => {
                        Outgoing::error(Some(id), error_code::INVALID_PARAMS, error)
                    }
                    None => stopping(),
                },
            }
        }
        "sounds.play" | "sounds.stop" | "sounds.state" | "sounds.volume" | "apps.list"
        | "apps.set" | "apps.setOutput" => {
            mixer_request(shared, request.method.as_str(), request.params, id).await
        }
        "hotkeys.set" => {
            let keys = request.params.get("hotkeys").cloned().unwrap_or_default();
            match serde_json::from_value::<Vec<Hotkey>>(keys) {
                Ok(keys) => {
                    let hotkeys = Arc::clone(&shared.hotkeys);
                    let refused = tokio::task::spawn_blocking(move || hotkeys.set(keys)).await;
                    Outgoing::result(id, json!({ "refused": refused.unwrap_or_default() }))
                }
                Err(error) => {
                    Outgoing::error(Some(id), error_code::INVALID_PARAMS, error.to_string())
                }
            }
        }
        "soundCheck.start" | "soundCheck.stop" | "soundCheck.state" => {
            let request = match request.method.as_str() {
                "soundCheck.start" => {
                    let seconds = request.params.get("seconds").and_then(Value::as_f64);
                    if seconds.is_some_and(|s| !s.is_finite() || s <= 0.0) {
                        return (
                            Outgoing::error(
                                Some(id),
                                error_code::INVALID_PARAMS,
                                "\"seconds\" must be a positive number".to_owned(),
                            ),
                            AfterReply::Continue,
                        );
                    }
                    SoundCheckRequest::Start(
                        seconds.map_or(micchain_core::sound_check::DEFAULT_SECONDS, |s| s as f32),
                    )
                }
                "soundCheck.stop" => SoundCheckRequest::Stop,
                _ => SoundCheckRequest::State,
            };
            match shared.audio.sound_check(request).await {
                Some(Ok(state)) => Outgoing::result(id, json!(state)),
                Some(Err(error)) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
                None => stopping(),
            }
        }
        "voice.record" | "voice.open" | "voice.state" | "voice.suggest" | "voice.play"
        | "voice.compare" | "voice.stop" | "voice.forget" => {
            match voice_request(&request.method, &request.params).await {
                Err(error) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
                Ok(request) => match shared.audio.voice(request).await {
                    Some(Ok(state)) => Outgoing::result(id, json!(state)),
                    Some(Err(error)) => {
                        Outgoing::error(Some(id), error_code::INVALID_PARAMS, error)
                    }
                    None => stopping(),
                },
            }
        }
        "channels.list"
        | "channels.levels"
        | "channels.listen"
        | "channels.set"
        | "channels.addGroup"
        | "channels.removeGroup"
        | "mixes.add"
        | "mixes.remove"
        | "mixes.set" => {
            channels_request(shared, request.method.as_str(), request.params, id).await
        }
        "cable.check" => match shared.audio.check_cable().await {
            Some(Ok(hearing)) => Outgoing::result(id, json!(hearing)),
            Some(Err(error)) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
            None => stopping(),
        },
        "cables.list" | "cables.prepare" => {
            use micchain_core::cable_setup;
            let playback = (request.method == "cables.prepare").then(|| {
                let id = request.params["playbackId"].as_str().unwrap_or_default();
                let keep: Vec<String> =
                    serde_json::from_value(request.params["keepDefaults"].clone())
                        .unwrap_or_default();
                (id.to_owned(), keep)
            });
            // Both block on Windows' audio service.
            let result = tokio::task::spawn_blocking(move || match playback {
                Some((id, keep)) => {
                    let result = cable_setup::prepare(&id, &keep);
                    match &result {
                        Ok(cable) => info!("set up the cable '{}'", cable.name),
                        Err(error) => crate::warn!("could not set up the cable: {error}"),
                    }
                    result.map(|cable| json!(cable))
                }
                None => cable_setup::list().map(|cables| json!({ "cables": cables })),
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            match result {
                Ok(result) => Outgoing::result(id, result),
                Err(error) => Outgoing::error(Some(id), error_code::DEVICE_ERROR, error),
            }
        }
        "tune.scope" => match tune_scope(shared, request.params) {
            Ok(reading) => Outgoing::result(id, reading),
            Err(error) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
        },
        "eq.scope" => match eq_scope(shared, request.params) {
            Ok(reading) => Outgoing::result(id, reading),
            Err(error) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
        },
        "routing.state" | "routing.moveWindows" | "routing.moveApp" => {
            let text = |key: &str| request.params[key].as_str().unwrap_or_default().to_owned();
            let (from, to, exe) = (text("from"), text("to"), text("exe"));
            // Calls go where everything does, unless they have their own.
            let calls = Some(text("calls")).filter(|calls| !calls.is_empty());
            let calls = calls.unwrap_or_else(|| to.clone());
            let apps = Arc::clone(&shared.apps);
            let method = request.method.clone();
            // All block on Windows' audio service.
            let result = tokio::task::spawn_blocking(move || {
                match method.as_str() {
                    "routing.moveWindows" => crate::routing::move_windows(&from, &to, &calls)?,
                    "routing.moveApp" => crate::routing::move_app(&apps, &exe, &to)?,
                    _ => {}
                }
                crate::routing::state()
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            match result {
                Ok(state) => Outgoing::result(id, json!(state)),
                Err(error) => Outgoing::error(Some(id), error_code::DEVICE_ERROR, error),
            }
        }
        "audio.delay" => match shared.audio.delay().await {
            Some(Ok(delay)) => Outgoing::result(id, json!(delay)),
            Some(Err(error)) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
            None => stopping(),
        },
        "level.check" => {
            let start = request
                .params
                .get("start")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            match shared.audio.check_level(start).await {
                Some(Ok(reading)) => Outgoing::result(id, json!(reading)),
                Some(Err(error)) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
                None => stopping(),
            }
        }
        "asio.drivers" => {
            let drivers: Vec<String> = micchain_core::asio::drivers()
                .into_iter()
                .map(|driver| driver.name)
                .collect();
            Outgoing::result(id, json!({ "drivers": drivers }))
        }
        "asio.controlPanel" => match shared.audio.asio_panel().await {
            Some(Ok(opened)) => Outgoing::result(id, opened),
            Some(Err(error)) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, error),
            None => stopping(),
        },
        "asio.retry" => match shared.audio.retry_asio().await {
            Some(state) => Outgoing::result(id, json!(state)),
            None => stopping(),
        },
        "diagnostics.report" => match shared.audio.diagnostics().await {
            Some(text) => Outgoing::result(id, json!({ "text": text })),
            None => stopping(),
        },
        "plugins.compatibility" => {
            let records = shared.audio.compat().list();
            let entries: Vec<Value> = records
                .iter()
                .map(|record| {
                    let mut entry = json!(record);
                    entry["summary"] = json!(record.summary());
                    entry
                })
                .collect();
            Outgoing::result(id, json!({ "plugins": entries }))
        }
        "plugins.resume" => {
            // Optional {"id"}: retry one quarantined instance only.
            let instance = request
                .params
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            audio_state(shared.audio.resume_plugins(instance).await)
        }
        "plugins.openEditor"
        | "plugins.embedEditor"
        | "plugins.resizeEditor"
        | "plugins.placeEditor"
        | "plugins.closeEditor"
        | "plugins.parameters"
        | "plugins.setParameter" => {
            plugin_request(shared, id, request.method.as_str(), &request.params).await
        }
        method::AUDIO_GET_STATE => audio_state(shared.audio.state().await),
        method::AUDIO_START => audio_state(shared.audio.set_enabled(true).await),
        method::AUDIO_STOP => audio_state(shared.audio.set_enabled(false).await),
        method::AUDIO_CONFIGURE => {
            // Absent params mean "change nothing", which is a valid way to read the state.
            let params = match request.params {
                Value::Null => json!({}),
                params => params,
            };
            match serde_json::from_value::<AudioSettingsPatch>(params) {
                Err(error) => {
                    Outgoing::error(Some(id), error_code::INVALID_PARAMS, error.to_string())
                }
                Ok(patch) => {
                    let elsewhere =
                        patch.monitor_device_id.is_some() || patch.render_device_id.is_some();
                    let done = shared.audio.configure_in_turn(patch).await;
                    if elsewhere {
                        shared.look_again.notify_one();
                    }
                    match done {
                        Some(Ok(state)) => Outgoing::result(id, json!(state)),
                        Some(Err(message)) => {
                            Outgoing::error(Some(id), error_code::INVALID_PARAMS, message)
                        }
                        None => stopping(),
                    }
                }
            }
        }
        other => Outgoing::error(
            Some(id),
            error_code::UNKNOWN_METHOD,
            format!("unknown method '{other}'"),
        ),
    };
    (reply, AfterReply::Continue)
}

async fn plugin_request(shared: &Shared, id: u64, method: &str, params: &Value) -> Outgoing {
    let invalid = |message: &str| Outgoing::error(Some(id), error_code::INVALID_PARAMS, message);
    let Some(instance) = params.get("id").and_then(Value::as_str) else {
        return invalid("expected the plugin instance \"id\"");
    };
    let host = shared.audio.plugins();
    let result = match method {
        "plugins.openEditor" => host.open_editor(instance).await.map(|()| json!({})),
        "plugins.closeEditor" => {
            // `embedded: true` closes only an editor shown inside the app,
            // never a separate window the user opened.
            let closed = if params.get("embedded").and_then(Value::as_bool) == Some(true) {
                host.close_embedded_editor(instance).await
            } else {
                host.close_editor(instance).await
            };
            closed.map(|closed| json!({ "closed": closed }))
        }
        "plugins.embedEditor" => {
            let (Some(parent), Some(x), Some(y)) = (
                params.get("parent").and_then(Value::as_u64),
                integer(params, "x"),
                integer(params, "y"),
            ) else {
                return invalid("expected \"parent\", \"x\" and \"y\"");
            };
            host.embed_editor(instance, parent as isize, (x, y))
                .await
                .map(|size| json!(size))
        }
        "plugins.resizeEditor" => {
            let (Some(width), Some(height)) = (integer(params, "width"), integer(params, "height"))
            else {
                return invalid("expected \"width\" and \"height\"");
            };
            // The first fit to the space the app offers is what the
            // compatibility record keeps.
            let fitted = host.resize_editor(instance, (width, height)).await;
            if let Ok(size) = &fitted {
                shared.audio.compat().editor(instance, size);
            }
            fitted.map(|size| json!(size))
        }
        "plugins.placeEditor" => {
            let (Some(x), Some(y)) = (integer(params, "x"), integer(params, "y")) else {
                return invalid("expected \"x\" and \"y\"");
            };
            let clip = match (
                integer(params, "clipX"),
                integer(params, "clipY"),
                integer(params, "clipWidth"),
                integer(params, "clipHeight"),
            ) {
                (Some(cx), Some(cy), Some(cw), Some(ch)) => Some((cx, cy, cw.max(0), ch.max(0))),
                _ => None,
            };
            let visible = params
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            host.place_editor(instance, (x, y), clip, visible)
                .await
                .map(|()| json!({}))
        }
        "plugins.parameters" => host
            .parameters(instance)
            .await
            .map(|parameters| json!({ "parameters": parameters })),
        _ => {
            let (Some(parameter), Some(value)) = (
                params.get("paramId").and_then(Value::as_u64),
                params.get("value").and_then(Value::as_f64),
            ) else {
                return invalid("expected \"paramId\" and \"value\"");
            };
            let Ok(parameter) = u32::try_from(parameter) else {
                return invalid("\"paramId\" is out of range");
            };
            host.set_parameter(instance, parameter, value)
                .await
                .map(|text| json!({ "text": text }))
        }
    };
    match result {
        Ok(result) => Outgoing::result(id, result),
        Err(message) => Outgoing::error(Some(id), error_code::PLUGIN_ERROR, message),
    }
}

/// The soundboard and app audio. Each runs away from the runtime: decoding a
/// sound and asking Windows about apps both block.
async fn mixer_request(shared: &Shared, method: &str, params: Value, id: u64) -> Outgoing {
    let sounds = Arc::clone(&shared.sounds);
    let apps = Arc::clone(&shared.apps);
    let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_owned);
    let number = |key: &str| params.get(key).and_then(Value::as_f64);
    let method = method.to_owned();
    let (sound, path, exe, name) = (text("id"), text("path"), text("exe"), text("name"));
    let (start, end, gain, volume) = (
        number("startMs"),
        number("endMs"),
        number("gain"),
        number("volume"),
    );
    let enabled = params.get("enabled").and_then(Value::as_bool);
    let level = |key: &str| number(key).map(|v| v as f32);
    let levels = (level("stream"), level("monitor"));
    let off_speakers = params.get("offSpeakers").and_then(Value::as_bool);
    let group = text("group");
    // The mixer shows the apps that make a sound.
    let listen = params.get("listen").and_then(Value::as_bool) == Some(true);
    let output_patch = (method == "apps.setOutput").then(|| params.clone());
    // A new quiet output is checked against what is heard right now.
    // So is where an app plays that starts to be shared.
    let audio_state = if output_patch.is_some() || (method == "apps.set" && enabled == Some(true)) {
        shared.audio.state().await
    } else {
        None
    };
    let devices = Arc::clone(&shared.devices);
    let channels = Arc::clone(&shared.channels);
    let work = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let state = |sounds: &crate::sounds::Sounds| {
            let bus = micchain_core::mix::Bus::get();
            json!({ "playing": sounds.playing(), "volume": bus.volume(), "running": bus.rate().is_some() })
        };
        let look = || match &audio_state {
            Some(state) => crate::once::look(
                &channels,
                &apps,
                state,
                &devices.recent().unwrap_or_default(),
            ),
            None => channels.set_places(None),
        };
        match method.as_str() {
            "sounds.play" => {
                let (Some(sound), Some(path)) = (sound, path) else {
                    return Err("expected \"id\" and \"path\"".to_owned());
                };
                sounds.play(
                    &sound,
                    std::path::Path::new(&path),
                    start.unwrap_or(0.0),
                    end,
                    gain.unwrap_or(1.0) as f32,
                )?;
                Ok(state(&sounds))
            }
            "sounds.stop" => {
                sounds.stop(sound.as_deref())?;
                Ok(state(&sounds))
            }
            "sounds.volume" => {
                let volume = volume.ok_or("expected \"volume\"")?;
                micchain_core::mix::Bus::get().set_volume(volume.clamp(0.0, 4.0) as f32);
                Ok(state(&sounds))
            }
            "sounds.state" => Ok(state(&sounds)),
            "apps.set" => {
                let exe = exe.ok_or("expected \"exe\"")?;
                if let Some(group) = group.as_deref()
                    && !group.is_empty()
                    && !channels.has_group(group)
                {
                    return Err("there is no such app group".to_owned());
                }
                // With levels it is shared at those, from its first sound on.
                if enabled == Some(true) && (levels.0.is_some() || levels.1.is_some()) {
                    let shared = crate::app_strips::share(&channels, &apps, &exe, name, levels);
                    // Also after an error, which must not leave it held back.
                    look();
                    shared?;
                    return Ok(
                        json!({ "apps": apps.list(listen), "output": apps.output().state() }),
                    );
                }
                apps.set(
                    &exe,
                    name,
                    enabled,
                    gain.map(|g| g as f32),
                    group,
                    off_speakers,
                )?;
                crate::app_strips::separate(&channels, &apps, false);
                look();
                Ok(json!({ "apps": apps.list(listen), "output": apps.output().state() }))
            }
            "apps.setOutput" => {
                let patch: crate::app_output::OutputPatch =
                    serde_json::from_value(output_patch.unwrap_or_default())
                        .map_err(|e| e.to_string())?;
                if let Some(state) = &audio_state
                    && let Ok(list) = devices.list()
                {
                    let context = output_context(&list, state, &channels.mixes());
                    apps.output().set_context(context);
                }
                apps.output().configure(patch)?;
                apps.reconcile();
                Ok(json!({ "apps": apps.list(listen), "output": apps.output().state() }))
            }
            _ => Ok(json!({ "apps": apps.list(listen), "output": apps.output().state() })),
        }
    });
    match work.await {
        Ok(Ok(result)) => Outgoing::result(id, result),
        Ok(Err(message)) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, message),
        Err(error) => Outgoing::error(Some(id), error_code::DEVICE_ERROR, error.to_string()),
    }
}

/// The key of a chain an editor looks at: "mic", "headphones" or the ID of a
/// mixer channel.
fn chain_key(shared: &Shared, chain: &str) -> Result<u64, String> {
    use micchain_core::eq_scope;
    match chain {
        "mic" => Ok(eq_scope::MIC),
        "headphones" => Ok(eq_scope::HEADPHONES),
        id => shared.channels.key_of(id),
    }
}

/// What one Tune effect did since it was last asked: see
/// [`micchain_core::tune::scope`]. Each point is its state, its note, and
/// what was sung and heard in cents above C-1.
fn tune_scope(shared: &Shared, params: Value) -> Result<Value, String> {
    use micchain_core::tune::scope;
    #[derive(serde::Deserialize)]
    struct Look {
        chain: String,
        index: usize,
        /// `next` of the last answer.
        #[serde(default)]
        after: Option<u32>,
    }
    let look: Look = serde_json::from_value(params).map_err(|error| error.to_string())?;
    let (points, next) = scope::read(chain_key(shared, &look.chain)?, look.index, look.after);
    let cents = |pitch: f32| (pitch * 100.0).round() as i32;
    let points: Vec<[i32; 4]> = points
        .iter()
        .map(|p| [p.state as i32, p.note, cents(p.sung), cents(p.heard)])
        .collect();
    Ok(json!({
        "everyMs": scope::EVERY_MS,
        "points": points,
        "next": next,
    }))
}

/// What one equalizer does now: see [`micchain_core::eq_scope`]. Levels are
/// in tenths of a dB, which keeps an answer short; it is asked for often.
fn eq_scope(shared: &Shared, params: Value) -> Result<Value, String> {
    use micchain_core::eq_scope;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Look {
        /// "mic", "headphones" or a mixer channel's ID.
        chain: String,
        index: usize,
        #[serde(default)]
        detail: eq_scope::Detail,
        #[serde(default)]
        speed: eq_scope::Speed,
    }
    let look: Look = serde_json::from_value(params).map_err(|error| error.to_string())?;
    let chain = chain_key(shared, &look.chain)?;
    let reading = shared
        .eq_scope
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .read(chain, look.index, look.detail, look.speed);
    let tenths = |levels: &[f32]| -> Vec<i32> {
        levels.iter().map(|db| (db * 10.0).round() as i32).collect()
    };
    Ok(json!({
        "sampleRate": reading.sample_rate,
        "before": tenths(&reading.before),
        "after": tenths(&reading.after),
        "bands": tenths(&reading.bands),
    }))
}

/// The mixer's channels: the soundboard, app groups and the second input.
/// Each runs away from the runtime: starting the second input blocks.
async fn channels_request(shared: &Shared, method: &str, params: Value, id: u64) -> Outgoing {
    use crate::channels::ChannelPatch;
    let channels = Arc::clone(&shared.channels);
    let apps = Arc::clone(&shared.apps);
    let method = method.to_owned();
    // The first app to be raised: nothing has looked where they play yet.
    let first = matches!(method.as_str(), "channels.set" | "mixes.set")
        && !matters_where_apps_play(&channels, &apps)
        && apps.any_shared();
    let audio_state = if first {
        shared.audio.state().await
    } else {
        None
    };
    let devices = Arc::clone(&shared.devices);
    let work = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        if let Some(state) = &audio_state {
            crate::once::look(
                &channels,
                &apps,
                state,
                &devices.recent().unwrap_or_default(),
            );
        }
        let list = |channels: &crate::channels::Channels| {
            json!({
                "channels": channels.list(),
                "mic": channels.mic(),
                "mixes": channels.mixes(),
                "running": micchain_core::mix::Bus::get().rate().is_some(),
            })
        };
        let name = || {
            params
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let group = || params.get("id").and_then(Value::as_str).map(str::to_owned);
        match method.as_str() {
            "channels.levels" => {
                // Only the meters, for polling at display rate.
                let levels: serde_json::Map<String, Value> = channels
                    .list()
                    .into_iter()
                    .map(|channel| (channel.id, json!(channel.peak)))
                    .collect();
                Ok(json!({ "levels": levels }))
            }
            "channels.listen" => {
                channels.listen(group().as_deref())?;
                Ok(json!({}))
            }
            "channels.set" => {
                let patch: ChannelPatch =
                    serde_json::from_value(params).map_err(|e| e.to_string())?;
                channels.set(patch)?;
                channels.reconcile();
                Ok(list(&channels))
            }
            "channels.addGroup" => {
                let name = name().ok_or("expected \"name\"")?;
                let id = channels.add_group(&name, None)?;
                let mut result = list(&channels);
                result["id"] = json!(id);
                Ok(result)
            }
            "channels.removeGroup" => {
                let group = group().ok_or("expected \"id\"")?;
                channels.remove_group(&group)?;
                apps.forget_group(&group);
                Ok(list(&channels))
            }
            "mixes.add" => {
                let name = name().ok_or("expected \"name\"")?;
                let id = channels.add_mix(&name)?;
                let mut result = list(&channels);
                result["id"] = json!(id);
                Ok(result)
            }
            "mixes.remove" => {
                let mix = group().ok_or("expected \"id\"")?;
                channels.remove_mix(&mix)?;
                Ok(list(&channels))
            }
            "mixes.set" => {
                let patch: crate::channels::MixPatch =
                    serde_json::from_value(params).map_err(|e| e.to_string())?;
                channels.set_mix(patch)?;
                Ok(list(&channels))
            }
            _ => Ok(list(&channels)),
        }
    });
    match work.await {
        Ok(Ok(result)) => Outgoing::result(id, result),
        Ok(Err(message)) => Outgoing::error(Some(id), error_code::INVALID_PARAMS, message),
        Err(error) => Outgoing::error(Some(id), error_code::DEVICE_ERROR, error.to_string()),
    }
}

/// Which outputs the quiet output must not be: any the user hears, the one
/// yap's mic plays to and those the user's mixes play on (an app there would
/// skip its channel and reach listeners twice).
fn output_context(
    devices: &[AudioDevice],
    state: &crate::audio::AudioState,
    mixes: &[crate::channels::MixInfo],
) -> crate::app_output::OutputContext {
    use micchain_core::devices::DataFlow;
    let mut blocked: Vec<(String, &'static str)> = Vec::new();
    let mut block = |id: Option<&str>, why: &'static str| {
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            blocked.push((id.to_owned(), why));
        }
    };
    let settings = &state.settings;
    const MIC: &str = "That's where your mic goes: apps there would skip their channel.";
    block(settings.render_device_id.as_deref(), MIC);
    if let Some(streams) = &state.streams {
        block(Some(&streams.render.device_id), MIC);
    }
    const HEARD: &str = "You hear that output, so apps there would stay on your speakers.";
    block(settings.monitor_device_id.as_deref(), HEARD);
    if settings.headphones.enabled {
        block(settings.headphones.source_device_id.as_deref(), HEARD);
        block(settings.headphones.output_device_id.as_deref(), HEARD);
    }
    for output in mixes.iter().flat_map(|mix| &mix.outputs) {
        block(
            Some(&output.device_id),
            "One of your mixes plays there: apps there would skip their channel.",
        );
    }
    let outputs = devices
        .iter()
        .filter(|device| device.flow == DataFlow::Render)
        .inspect(|device| {
            // Also where nothing plays by default.
            if micchain_core::goxlr::is_goxlr(&device.name) {
                block(
                    Some(&device.id),
                    "That's a channel of your GoXLR, which you hear in its headphones.",
                );
            }
            if device.is_default || device.is_default_communications {
                block(
                    Some(&device.id),
                    "That's your Windows default output, which you hear.",
                );
            }
        })
        .map(|device| (device.id.clone(), device.name.clone()))
        .collect();
    crate::app_output::OutputContext { outputs, blocked }
}

/// A pixel coordinate or size from a request.
fn integer(params: &Value, key: &str) -> Option<i32> {
    params
        .get(key)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
}
