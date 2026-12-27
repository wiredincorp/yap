use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use micchain_core::cable::CableDelay;
use micchain_core::devices::{DataFlow, DeviceService};
use micchain_core::dsp::InputChannels;
use micchain_engine::audio::{AudioHandle, AudioStatus, PresetCommand};
use micchain_engine::server::{Server, ServerConfig};
use micchain_engine::settings::{AudioSettingsPatch, HeadphoneSettingsPatch};
use micchain_engine::soak::{self, SoakOptions};
use micchain_engine::tray::{Tray, TrayAudio, TrayDevice, TrayEvent, TrayStatus};
use micchain_engine::{info, log, pipe, settings, warn};
use tokio::sync::{Notify, broadcast};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

const USAGE: &str = "\
yap-engine - the yap audio engine

USAGE:
    yap-engine [OPTIONS]                      Run the engine
    yap-engine --list-devices                 Print active audio endpoints as JSON
    yap-engine --soak <SECONDS> [...]         Run the microphone path and report stability
    yap-engine --inspect-vst3 <PATH>          Inspect a VST3 factory in this child
    yap-engine --probe-vst3 <PATH> [--class ID] [--param ID=VALUE]   Probe synthetic stereo processing
    yap-engine --app-output <DEVICE|default> <PID>...   Set the output of the app that owns PID

ENGINE OPTIONS:
    --pipe <NAME>        Control pipe to serve (default: one per logon session)
    --settings <PATH>    Settings file (default: %APPDATA%\\MicChain\\settings.json)
    --exit-when-idle     Exit when no client is connected and audio is off
    --ephemeral          Keep settings in memory; no tray icon and no log file
    --version            Print the engine version and exit
    --help               Print this help and exit

SOAK OPTIONS:
    --audible            Play the microphone through the output (default: muted)
    --default-period     Use the default buffer instead of the smallest one
    --capture-device <ID>  Use this recording endpoint (default: Windows default)
    --render-device <ID>   Use this playback endpoint (default: Windows default)
    --exclusive-capture  Take the recording endpoint for this run alone
    --exclusive-render   Take the playback endpoint for this run alone
    --no-asio            Use WASAPI even when the input device has an ASIO driver
    --asio-driver <NAME> Record through this registered ASIO driver (ASIO4ALL, FlexASIO...)
    --asio-long-buffer   Use ASIO even when its buffer adds delay over Windows' period
    --asio-buffer <SIZE> lowest, balanced (the driver panel's size) or safe
    --measure-cable      Measure the delay to a virtual cable from its recording side
                         (needs --audible: the cable must carry sound)
    --margin-ms <MS>     Reserve kept beyond the worst case seen (default: 1)
    --channel <N>        Use capture channel N alone on both sides (1-based)
    --mix                Use the first two capture channels averaged on both sides
                         (default: the first two as they are)
    --trace-render       Include bounded render timing samples (diagnostics only)
    --monitor            Also attach the monitor tap on the default playback device
                         (zero gain unless --audible); reports its cost per thread
    --monitor-device <ID>  Like --monitor, on the given playback endpoint
    --direct               Play that monitor through the input's ASIO driver
";

/// What the user sees when they double-click the app next to the engine.
const APP_FILE_NAME: &str = "yap.exe";

struct ServeOptions {
    pipe_name: String,
    exit_when_idle: bool,
    settings_path: Option<PathBuf>,
    ephemeral: bool,
}

enum Mode {
    Serve(ServeOptions),
    ListDevices,
    InspectPlugin(PathBuf),
    ProbePlugin(
        PathBuf,
        Option<micchain_engine::plugin_probe::ProbeParameter>,
        Option<String>,
    ),
    Soak(SoakOptions),
    AppOutput(Vec<String>),
    /// One suggestion for a recording, from standard input to output.
    TuneVoice,
    Version,
    Help,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Mode, String> {
    let mut serve = ServeOptions {
        pipe_name: pipe::default_pipe_name(),
        exit_when_idle: false,
        settings_path: None,
        ephemeral: false,
    };
    let mut soak: Option<SoakOptions> = None;
    let mut list_devices = false;

    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |what: &str| args.next().ok_or(format!("{arg} requires {what}"));
        match arg.as_str() {
            "--pipe" => serve.pipe_name = value("a pipe name")?,
            "--settings" => serve.settings_path = Some(PathBuf::from(value("a file path")?)),
            "--exit-when-idle" => serve.exit_when_idle = true,
            "--ephemeral" => serve.ephemeral = true,
            "--list-devices" => list_devices = true,
            "--tune-voice" => return Ok(Mode::TuneVoice),
            "--app-output" => return Ok(Mode::AppOutput(args.collect())),
            "--inspect-vst3" => {
                return Ok(Mode::InspectPlugin(PathBuf::from(value("a VST3 path")?)));
            }
            "--probe-vst3" => {
                let path = PathBuf::from(value("a VST3 path")?);
                let (mut parameter, mut class) = (None, None);
                while let Some(flag) = args.next() {
                    match flag.as_str() {
                        "--param" if parameter.is_none() => {
                            parameter = Some(micchain_engine::plugin_probe::ProbeParameter::parse(
                                &args.next().ok_or("--param requires ID=VALUE")?,
                            )?);
                        }
                        "--class" if class.is_none() => {
                            class = Some(args.next().ok_or("--class requires a class ID")?);
                        }
                        other => return Err(format!("Unknown or repeated probe option {other}")),
                    }
                }
                return Ok(Mode::ProbePlugin(path, parameter, class));
            }
            "--soak" => {
                let seconds: u64 = value("a number of seconds")?
                    .parse()
                    .map_err(|_| "--soak requires a whole number of seconds")?;
                soak = Some(SoakOptions {
                    duration: Duration::from_secs(seconds),
                    audible: false,
                    low_latency: true,
                    exclusive_capture: false,
                    exclusive_render: false,
                    asio: true,
                    asio_driver: None,
                    asio_long_buffer: false,
                    asio_buffer: Default::default(),
                    margin_ms: None,
                    cable_delay: CableDelay::Estimate,
                    capture_device: None,
                    render_device: None,
                    input_channels: InputChannels::Stereo,
                    trace_render: false,
                    monitor: None,
                    direct: false,
                });
            }
            "--audible"
            | "--default-period"
            | "--capture-device"
            | "--render-device"
            | "--channel"
            | "--mix"
            | "--trace-render"
            | "--monitor"
            | "--monitor-device"
            | "--direct"
            | "--exclusive-capture"
            | "--exclusive-render"
            | "--no-asio"
            | "--asio-driver"
            | "--asio-long-buffer"
            | "--asio-buffer"
            | "--measure-cable"
            | "--margin-ms" => {
                let options = soak
                    .as_mut()
                    .ok_or(format!("{arg} only applies after --soak"))?;
                match arg.as_str() {
                    "--audible" => options.audible = true,
                    "--default-period" => options.low_latency = false,
                    "--exclusive-capture" => options.exclusive_capture = true,
                    "--exclusive-render" => options.exclusive_render = true,
                    "--no-asio" => options.asio = false,
                    "--asio-driver" => {
                        options.asio_driver = Some(value("an ASIO driver name")?);
                    }
                    "--asio-long-buffer" => options.asio_long_buffer = true,
                    "--asio-buffer" => {
                        options.asio_buffer = match value("lowest, balanced or safe")?.as_str() {
                            "lowest" => micchain_core::asio::BufferChoice::Lowest,
                            "balanced" => micchain_core::asio::BufferChoice::Balanced,
                            "safe" => micchain_core::asio::BufferChoice::Safe,
                            _ => return Err("--asio-buffer is lowest, balanced or safe".into()),
                        };
                    }
                    "--measure-cable" => options.cable_delay = CableDelay::Measure,
                    "--margin-ms" => {
                        options.margin_ms = Some(
                            value("a number of milliseconds")?
                                .parse()
                                .map_err(|_| "--margin-ms requires a number")?,
                        );
                    }
                    "--capture-device" => {
                        options.capture_device = Some(value("a recording device ID")?)
                    }
                    "--render-device" => {
                        options.render_device = Some(value("a playback device ID")?)
                    }
                    "--trace-render" => options.trace_render = true,
                    "--direct" => options.direct = true,
                    "--mix" => options.input_channels = InputChannels::Mix,
                    "--monitor" => options.monitor = Some(options.monitor.take().flatten()),
                    "--monitor-device" => {
                        options.monitor = Some(Some(value("a playback device ID")?));
                    }
                    _ => {
                        let channel: u16 = value("a channel number")?
                            .parse()
                            .ok()
                            .filter(|&channel| channel >= 1)
                            .ok_or("--channel requires a channel number starting at 1")?;
                        options.input_channels = InputChannels::Single(channel - 1);
                    }
                }
            }
            "--version" => return Ok(Mode::Version),
            "--help" | "-h" => return Ok(Mode::Help),
            other => return Err(format!("unknown argument '{other}'")),
        }
    }

    Ok(match soak {
        Some(options) => Mode::Soak(options),
        None if list_devices => Mode::ListDevices,
        None => Mode::Serve(serve),
    })
}

fn main() -> ExitCode {
    let mode = match parse_args(std::env::args().skip(1)) {
        Ok(mode) => mode,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match mode {
        Mode::Help => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Mode::Version => {
            println!("yap-engine {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Mode::InspectPlugin(path) => match micchain_engine::plugins::inspect(&path) {
            Ok(result) => {
                println!(
                    "{}",
                    serde_json::to_string(&result).expect("inspection serializes")
                );
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Mode::ProbePlugin(path, parameter, class) => {
            match micchain_engine::plugin_probe::probe(&path, parameter, class.as_deref()) {
                Ok(result) => {
                    println!(
                        "{}",
                        serde_json::to_string(&result).expect("probe serializes")
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        Mode::AppOutput(args) => ExitCode::from(micchain_engine::app_output::run_child(&args)),
        Mode::TuneVoice => {
            match micchain_engine::voice_work::run_child(io::stdin().lock(), io::stdout().lock()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Mode::ListDevices => match list_devices() {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        },
        Mode::Soak(options) => match soak::run(&options) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).expect("the report serializes")
                );
                if report.clean {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        },
        Mode::Serve(options) => match serve(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                eprintln!(
                    "error: the control pipe is already in use; another engine is probably running ({error})"
                );
                ExitCode::from(3)
            }
            Err(error) => {
                warn!("engine failed: {error}");
                ExitCode::FAILURE
            }
        },
    }
}

fn list_devices() -> Result<String, String> {
    let service = DeviceService::start(|| {}).map_err(|e| e.to_string())?;
    let devices = service.list().map_err(|e| e.to_string())?;
    serde_json::to_string_pretty(&devices).map_err(|e| e.to_string())
}

/// How long the process may take to go once everything has stopped.
const EXIT_LIMIT: Duration = Duration::from_secs(5);

fn serve(options: ServeOptions) -> io::Result<()> {
    let settings_path = if options.ephemeral {
        None
    } else {
        options.settings_path.or_else(settings::default_path)
    };
    if !options.ephemeral
        && let Some(root) = std::env::var_os("LOCALAPPDATA")
    {
        log::init(
            &PathBuf::from(root)
                .join("MicChain")
                .join("logs")
                .join("engine.log"),
        );
    }

    // The worker threads that ask Windows about devices and apps come and go.
    // Without this, COM starts and stops with each of them.
    // SAFETY: has no requirements; it lasts until the process ends.
    if let Err(error) = unsafe { CoIncrementMTAUsage() } {
        warn!("COM is not kept ready: {error}");
    }

    // The control plane is light; one thread keeps it out of the way of audio.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        // Bind before showing the tray icon, so a second engine that loses the
        // race for the pipe never flashes an icon.
        let server = Server::bind(ServerConfig {
            pipe_name: options.pipe_name.clone(),
            exit_when_idle: options.exit_when_idle,
            settings_path,
            plugin_probe: std::env::current_exe().ok(),
        })?;
        info!(
            "engine {} serving {}",
            env!("CARGO_PKG_VERSION"),
            options.pipe_name
        );

        let exit = Arc::new(Notify::new());
        let tray = if options.ephemeral {
            None
        } else {
            let status = Arc::new(Mutex::new(TrayStatus::default()));
            let (actions, mut chosen) = tokio::sync::mpsc::unbounded_channel::<TrayEvent>();
            // The tray thread must not block: hand its choices to this runtime.
            let tray = Tray::show(Arc::clone(&status), move |event| {
                let _ = actions.send(event);
            });
            if let Some(tray) = &tray {
                let notifier = tray.notifier();
                let (choice_devices, choice_status) = (server.devices(), Arc::clone(&status));
                let (audio, devices, mut events) =
                    (server.audio(), server.devices(), server.subscribe());
                tokio::spawn(async move {
                    // Follow every state and device change the app sees.
                    loop {
                        refresh_tray(&audio, &devices, &status).await;
                        notifier.status_changed();
                        match events.recv().await {
                            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                        // A change often arrives as a short burst; read it once.
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        while let Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) =
                            events.try_recv()
                        {}
                    }
                });
                let (audio, exit) = (server.audio(), Arc::clone(&exit));
                tokio::spawn(async move {
                    while let Some(event) = chosen.recv().await {
                        let switch = matches!(
                            event,
                            TrayEvent::SetMuted(_)
                                | TrayEvent::SetMonitor(_)
                                | TrayEvent::SetBypassed(_)
                        );
                        apply_tray_choice(&audio, &exit, event).await;
                        // The flyout flips a switch before the engine answers. A refused
                        // change sends no state event, so show the engine's state again.
                        if switch {
                            refresh_tray(&audio, &choice_devices, &choice_status).await;
                            notifier.status_changed();
                        }
                    }
                });
            }
            tray
        };

        let result = server.run(exit.notified()).await;
        micchain_engine::tray::engine_stopped();
        drop(tray);
        info!("engine stopped");
        result
    });
    // Everything is saved. A driver or plugin that hangs must not keep the
    // process, and with it the pipe the next engine needs.
    std::thread::spawn(|| {
        std::thread::sleep(EXIT_LIMIT);
        warn!("the engine does not exit by itself; ending it");
        // SAFETY: ends this process.
        unsafe {
            let _ = TerminateProcess(GetCurrentProcess(), 0);
        }
    });
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

/// Reads what the tray shows: audio state, devices and preset names.
async fn refresh_tray(
    audio: &AudioHandle,
    devices: &Arc<DeviceService>,
    status: &Mutex<TrayStatus>,
) {
    let Some(state) = audio.state().await else {
        return;
    };
    let presets = match audio.preset(PresetCommand::List).await {
        Some(Ok(result)) => result["names"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let listed = {
        let devices = Arc::clone(devices);
        tokio::task::spawn_blocking(move || devices.list())
            .await
            .ok()
            .and_then(Result::ok)
    };
    let mut next = status
        .lock()
        .map(|current| current.clone())
        .unwrap_or_default();
    if let Some(listed) = listed {
        let of = |flow: DataFlow| {
            listed
                .iter()
                .filter(|device| device.flow == flow)
                .map(|device| TrayDevice {
                    id: device.id.clone(),
                    name: device.name.clone(),
                })
                .collect()
        };
        next.inputs = of(DataFlow::Capture);
        next.outputs = of(DataFlow::Render);
    }
    let settings = &state.settings;
    next.audio = match state.status {
        AudioStatus::Running => TrayAudio::Running,
        AudioStatus::Stopped => TrayAudio::Stopped,
        _ => TrayAudio::Recovering(state.error.clone().unwrap_or_default()),
    };
    next.muted = settings.muted;
    next.headphones = match state.headphones.status {
        AudioStatus::Running => TrayAudio::Running,
        AudioStatus::Stopped => TrayAudio::Stopped,
        AudioStatus::Recovering => {
            TrayAudio::Recovering(state.headphones.error.clone().unwrap_or_default())
        }
    };
    next.headphone_route_chosen = settings.headphones.source_device_id.is_some()
        && settings.headphones.output_device_id.is_some();
    next.monitor = settings.monitor_enabled;
    next.bypassed = settings.chain.bypassed;
    next.effects = settings.chain.effects.len();
    next.input = settings.capture_device_id.clone();
    next.output = settings.render_device_id.clone();
    next.input_name = state
        .streams
        .as_ref()
        .map(|streams| streams.capture.device_name.clone());
    next.output_name = state
        .streams
        .as_ref()
        .map(|streams| streams.render.device_name.clone());
    next.presets = presets;
    if let Ok(mut current) = status.lock() {
        *current = next;
    }
}

/// Carries out a tray choice the way the app would, so the app sees the
/// resulting state through its usual events.
async fn apply_tray_choice(audio: &AudioHandle, exit: &Notify, event: TrayEvent) {
    let configure = |patch: AudioSettingsPatch| async move {
        if let Some(Err(error)) = audio.configure(patch).await {
            warn!("tray: {error}");
        }
    };
    match event {
        TrayEvent::Open => open_app(),
        TrayEvent::Exit => exit.notify_one(),
        TrayEvent::SetEnabled(enabled) => {
            audio.set_enabled(enabled).await;
        }
        TrayEvent::SetHeadphones(enabled) => {
            if let Some(Err(error)) = audio
                .configure_headphones(HeadphoneSettingsPatch {
                    enabled: Some(enabled),
                    ..Default::default()
                })
                .await
            {
                warn!("tray: {error}");
            }
        }
        TrayEvent::SetMuted(muted) => {
            configure(AudioSettingsPatch {
                muted: Some(muted),
                ..Default::default()
            })
            .await
        }
        TrayEvent::SetMonitor(on) => {
            configure(AudioSettingsPatch {
                monitor_enabled: Some(on),
                ..Default::default()
            })
            .await
        }
        TrayEvent::SetInput(id) => {
            configure(AudioSettingsPatch {
                capture_device_id: Some(id),
                ..Default::default()
            })
            .await
        }
        TrayEvent::SetOutput(id) => {
            configure(AudioSettingsPatch {
                render_device_id: Some(id),
                ..Default::default()
            })
            .await
        }
        TrayEvent::SetBypassed(bypassed) => {
            if let Some(state) = audio.state().await {
                let mut chain = state.settings.chain;
                chain.bypassed = bypassed;
                if let Some(Err(error)) = audio.set_chain(chain).await {
                    warn!("tray: {error}");
                }
            }
        }
        TrayEvent::LoadPreset(name) => {
            if let Some(Err(error)) = audio.preset(PresetCommand::Load(name)).await {
                warn!("tray: {error}");
            }
        }
    }
}

/// Starts the app that sits next to the engine. The app is single-instance,
/// so this brings an existing window forward instead of opening a second one.
fn open_app() {
    let app = std::env::current_exe()
        .ok()
        .and_then(|engine| Some(engine.parent()?.join(APP_FILE_NAME)));
    match app {
        Some(app) if app.is_file() => {
            if let Err(error) = std::process::Command::new(&app).spawn() {
                warn!("could not start {}: {error}", app.display());
            }
        }
        _ => warn!("{APP_FILE_NAME} was not found next to the engine"),
    }
}
