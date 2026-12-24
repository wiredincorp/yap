//! Live named-pipe JSON-RPC v2 client and lock-free shared-memory meter reader
//! for `yap-engine.exe`.

use std::collections::HashMap;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::chain_types::ChainConfig;
use serde::Deserialize;
use serde_json::{Value, json};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateEventW, GetCurrentProcessId, OpenProcess, PROCESS_SYNCHRONIZE,
    WaitForSingleObject,
};
use windows::core::HSTRING;

pub const METER_MAGIC: u32 = 0x4D43_4D32;
pub const METER_BYTES: usize = 112;
pub const ANALYSIS_MAGIC: u32 = 0x4D43_4132;
pub const SPECTRUM_BINS: usize = 256;
const MAX_STAGES: usize = 16;
pub const ANALYSIS_VALUES: usize = 2 * SPECTRUM_BINS + 2 * MAX_STAGES + MAX_STAGES * 8;
pub const ANALYSIS_BYTES: usize = 40 + 4 * ANALYSIS_VALUES;

#[repr(C)]
struct AnalysisBlock {
    magic: u32,
    version: u32,
    sequence: AtomicU64,
    sample_rate: AtomicU32,
    bins: u32,
    stages: u32,
    bands: u32,
    flags: AtomicU32,
    reserved: u32,
    values: [AtomicU32; ANALYSIS_VALUES],
}

/// Lock-free read-only mapping of `yap-engine`'s shared-memory FFT analysis block.
pub struct AnalysisReader {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// SAFETY: Read-only mapping valid until `Drop`.
unsafe impl Send for AnalysisReader {}
unsafe impl Sync for AnalysisReader {}

impl AnalysisReader {
    pub fn open(name: &str) -> io::Result<Self> {
        // SAFETY: Opens `yap-engine`'s shared analysis section for read-only access.
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name))
                .map_err(io::Error::other)?;
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, ANALYSIS_BYTES);
            if view.Value.is_null() {
                let err = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(err);
            }
            let block = &*view.Value.cast::<AnalysisBlock>();
            if block.magic != ANALYSIS_MAGIC || block.version != 1 {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected analysis shared memory header",
                ));
            }
            Ok(Self { handle, view })
        }
    }

    /// Reads the latest analysis frame, or `None` while audio is stopped.
    pub fn read(&self) -> Option<AnalysisFrame> {
        // SAFETY: Valid page-aligned mapping owned by `self`.
        let block = unsafe { &*self.view.Value.cast::<AnalysisBlock>() };
        for _ in 0..4 {
            let seq1 = block.sequence.load(Ordering::Acquire);
            if seq1 & 1 != 0 {
                continue;
            }
            if block.flags.load(Ordering::Acquire) & 1 == 0 {
                return None;
            }
            let take = |from: usize, len: usize| -> Vec<f32> {
                block.values[from..from + len]
                    .iter()
                    .map(|slot| f32::from_bits(slot.load(Ordering::Relaxed)))
                    .collect()
            };
            let frame = AnalysisFrame {
                sequence: seq1,
                input: take(0, SPECTRUM_BINS),
                output: take(SPECTRUM_BINS, SPECTRUM_BINS),
                stage_input_db: take(2 * SPECTRUM_BINS, MAX_STAGES),
                stage_reduction_db: take(2 * SPECTRUM_BINS + MAX_STAGES, MAX_STAGES),
            };
            if block.sequence.load(Ordering::Acquire) == seq1 {
                return Some(frame);
            }
        }
        None
    }
}

/// One published analysis frame: log-spaced spectra in dB before and after the
/// chain, and each effect's input level and gain reduction (0 or negative).
#[derive(Debug, Clone, Default)]
pub struct AnalysisFrame {
    pub sequence: u64,
    pub input: Vec<f32>,
    pub output: Vec<f32>,
    pub stage_input_db: Vec<f32>,
    pub stage_reduction_db: Vec<f32>,
}

impl Drop for AnalysisReader {
    fn drop(&mut self) {
        // SAFETY: Releases mapping and handle acquired in `open`.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[repr(C)]
struct MeterBlock {
    magic: u32,
    version: u32,
    sequence: AtomicU64,
    values: [AtomicU64; 12],
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MeterSnapshot {
    pub input_peak: f32,
    pub output_peak: f32,
    pub latency_ms: f32,
    pub running: bool,
}

/// Lock-free read-only mapping of `yap-engine`'s shared-memory meter block.
pub struct MeterReader {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// SAFETY: The mapped view is read-only and remains valid until `Drop`.
unsafe impl Send for MeterReader {}
unsafe impl Sync for MeterReader {}

impl MeterReader {
    pub fn open(name: &str) -> io::Result<Self> {
        // SAFETY: Opens a named shared-memory section created by `yap-engine.exe` for read-only access.
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name))
                .map_err(io::Error::other)?;
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, METER_BYTES);
            if view.Value.is_null() {
                let err = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(err);
            }
            let block = &*view.Value.cast::<MeterBlock>();
            if block.magic != METER_MAGIC || block.version != 1 {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected meter shared memory header",
                ));
            }
            Ok(Self { handle, view })
        }
    }

    pub fn read(&self) -> MeterSnapshot {
        // SAFETY: Mapping is valid and page-aligned for the lifetime of `self`.
        let block = unsafe { &*self.view.Value.cast::<MeterBlock>() };
        for _ in 0..4 {
            let seq1 = block.sequence.load(Ordering::Acquire);
            if seq1 & 1 != 0 {
                continue;
            }
            let input_bits = block.values[7].load(Ordering::Relaxed) as u32;
            let output_bits = block.values[8].load(Ordering::Relaxed) as u32;
            let latency_bits = block.values[9].load(Ordering::Relaxed) as u32;
            let running = block.values[11].load(Ordering::Relaxed) != 0;
            let seq2 = block.sequence.load(Ordering::Acquire);
            if seq1 == seq2 {
                return MeterSnapshot {
                    input_peak: f32::from_bits(input_bits),
                    output_peak: f32::from_bits(output_bits),
                    latency_ms: f32::from_bits(latency_bits),
                    running,
                };
            }
        }
        MeterSnapshot::default()
    }
}

impl Drop for MeterReader {
    fn drop(&mut self) {
        // SAFETY: Closes resources created in `MeterReader::open`.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub version: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub flow: String,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HeadphoneSettings {
    pub enabled: bool,
    pub source_device_id: Option<String>,
    pub output_device_id: Option<String>,
    pub gain_db: f32,
    pub chain: ChainConfig,
    pub route_windows_output: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineAudioSettings {
    pub capture_device_id: Option<String>,
    pub render_device_id: Option<String>,
    pub gain_db: f32,
    pub muted: bool,
    pub chain: ChainConfig,
    pub monitor_enabled: bool,
    pub monitor_device_id: Option<String>,
    pub monitor_tap: String,
    /// Hear yourself through the interface's own driver, not Windows.
    pub monitor_direct: bool,
    pub input_channels: String,
    pub engine_preset: String,
    pub low_latency: bool,
    pub margin_ms: f32,
    pub asio: bool,
    pub asio_buffer: String,
    pub gain_lock: bool,
    pub headphones: HeadphoneSettings,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamInfo {
    pub device_id: String,
    pub device_name: String,
    pub sample_rate: u32,
    pub asio_driver: Option<String>,
    /// The headphones that the input's own driver plays to as well.
    pub direct: Option<DirectOutput>,
    /// Why it doesn't, when it was asked to.
    pub direct_refused: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DirectOutput {
    pub device_name: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Streams {
    pub capture: StreamInfo,
    pub render: StreamInfo,
    pub sample_rate: u32,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginStatus {
    pub id: String,
    pub loaded: bool,
    pub error: Option<String>,
    pub quarantined: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HeadphoneState {
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineAudioState {
    pub status: String,
    pub error: Option<String>,
    pub settings: EngineAudioSettings,
    pub streams: Option<Streams>,
    pub monitor_error: Option<String>,
    pub plugins: Vec<PluginStatus>,
    pub plugins_suspended: Option<String>,
    pub headphones: Option<HeadphoneState>,
}

/// A mixer channel: the soundboard, an app group or the second input.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelInfo {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub level: f32,
    pub muted: bool,
    pub chain: ChainConfig,
    pub stream: f32,
    pub monitor: f32,
    pub held: Held,
    pub enabled: Option<bool>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub error: Option<String>,
}

/// The mixes a channel is kept out of whatever its level there, because they
/// have its sound already, and why.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Held {
    pub stream: Option<String>,
    pub monitor: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MicMix {
    pub stream: f32,
    pub monitor: f32,
}

impl Default for MicMix {
    fn default() -> Self {
        Self {
            stream: 1.0,
            monitor: 1.0,
        }
    }
}

/// Where one of the user's mixes plays.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MixOutput {
    pub device_id: String,
    pub device_name: Option<String>,
    pub running: bool,
    pub error: Option<String>,
    /// For a virtual cable: the recording side other apps pick.
    pub recording_id: Option<String>,
}

/// A mix of the user's own: how loud the mic and each channel are in it.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MixInfo {
    pub id: String,
    pub name: String,
    pub muted: bool,
    pub mic: f32,
    /// By channel; one that is missing is not in the mix.
    pub levels: HashMap<String, f32>,
    pub outputs: Vec<MixOutput>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelList {
    pub channels: Vec<ChannelInfo>,
    pub mic: MicMix,
    pub mixes: Vec<MixInfo>,
    pub running: bool,
    pub id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AppInfo {
    pub exe: String,
    pub name: String,
    pub running: bool,
    pub active: bool,
    /// Heard right now: an app can keep its sound open in silence.
    pub audible: bool,
    pub enabled: bool,
    pub gain: f32,
    pub capturing: bool,
    pub error: Option<String>,
    pub group: Option<String>,
    /// Its executable, for its icon.
    pub path: Option<String>,
    /// Asked to leave the speakers while it is shared.
    pub off_speakers: bool,
    /// It has left them.
    pub speakers_off: bool,
    pub output_error: Option<String>,
}

/// Where shared apps go when they leave the speakers.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppOutput {
    pub enabled: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    /// Whether Windows still lets yap move apps.
    pub available: bool,
    pub problem: Option<String>,
}

impl Default for AppOutput {
    fn default() -> Self {
        Self {
            enabled: false,
            device_id: None,
            device_name: None,
            available: true,
            problem: None,
        }
    }
}

/// Recording a few seconds of the finished mic, then playing them back.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundCheck {
    /// "recording", "waiting", "playing", "done" or "stopped".
    pub phase: String,
    pub seconds: f32,
    pub position: f32,
    pub peak_db: Option<f32>,
    pub output: Option<String>,
    pub error: Option<String>,
}

impl SoundCheck {
    pub fn is_active(&self) -> bool {
        matches!(self.phase.as_str(), "recording" | "waiting" | "playing")
    }
}

/// How loud the microphone was over five seconds of talking.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LevelReading {
    pub measuring: bool,
    pub progress: f32,
    pub speech_peak_db: Option<f32>,
    pub loudest_db: Option<f32>,
    pub floor_db: Option<f32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundPlaying {
    pub id: String,
    /// How far it has played, moved on between the engine's reports.
    pub progress: f32,
    /// The last report, moved on by the time since.
    #[serde(skip)]
    pub reported: f32,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundboardState {
    pub playing: Vec<SoundPlaying>,
    pub volume: f32,
    pub running: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeterDescriptor {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEditorSize {
    pub width: i32,
    pub height: i32,
    /// Whether all of it fits the space last asked for.
    #[serde(default = "yes")]
    pub fits: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Connected {
        info: EngineInfo,
        devices: Vec<AudioDeviceInfo>,
        state: EngineAudioState,
    },
    Disconnected(String),
    AudioState(EngineAudioState),
    DevicesChanged(Vec<AudioDeviceInfo>),
    /// A global hotkey was used: its action, and why it did nothing.
    Hotkey(String, Option<String>),
    PluginEditorSize {
        id: String,
        width: i32,
        height: i32,
    },
    /// The answer to [`EngineClient::request`].
    Reply {
        tag: &'static str,
        result: Result<Value, String>,
    },
    Error(String),
}

/// Who hears the answer to a call.
enum Pending {
    Channel(mpsc::Sender<Result<Value, String>>),
    Tagged(&'static str),
}

enum OutboundCmd {
    Call {
        method: String,
        params: Value,
        reply: Option<Pending>,
    },
    Shutdown,
}

pub struct EngineClient {
    tx: mpsc::Sender<OutboundCmd>,
    events: Arc<Mutex<Vec<EngineEvent>>>,
    meters: Arc<Mutex<Option<MeterReader>>>,
    analysis: Arc<Mutex<Option<AnalysisReader>>>,
    headphone_analysis: Arc<Mutex<Option<AnalysisReader>>>,
    mixer_analysis: Arc<Mutex<Option<AnalysisReader>>>,
    connected: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
}

pub fn default_pipe_name() -> String {
    let mut session = 0u32;
    // SAFETY: Queries current process Windows logon session id.
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
    }
    format!(r"\\.\pipe\MicChain.Engine.v2.s{session}")
}

fn resolve_engine_path(explicit: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(path) = explicit.filter(|p| p.exists()) {
        return Some(path);
    }
    if let Ok(env_path) = std::env::var("MICCHAIN_ENGINE_PATH") {
        let p = PathBuf::from(env_path);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("yap-engine.exe");
        if sibling.exists() {
            return Some(sibling);
        }
    }
    // Optimised builds first: a debug engine is too slow for noise suppression
    // and plugins at low latency, and crackles.
    for candidate in [
        "target/release/yap-engine.exe",
        "target/release-test/yap-engine.exe",
        "target/debug/yap-engine.exe",
    ] {
        let p = PathBuf::from(candidate);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// The engine this app starts, also used to look into plugins.
pub fn engine_path() -> Option<PathBuf> {
    resolve_engine_path(None)
}

struct PipeHandle(HANDLE);
// SAFETY: Overlapped Win32 pipe handle supports concurrent ReadFile & WriteFile from separate threads.
unsafe impl Send for PipeHandle {}
unsafe impl Sync for PipeHandle {}

impl Drop for PipeHandle {
    fn drop(&mut self) {
        // SAFETY: Valid handle owned by `Arc<PipeHandle>`.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open_overlapped_pipe(pipe_name: &str) -> io::Result<Arc<PipeHandle>> {
    // SAFETY: Standard Win32 CreateFileW on named pipe with FILE_FLAG_OVERLAPPED for full duplex I/O.
    unsafe {
        let handle = CreateFileW(
            &HSTRING::from(pipe_name),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
        .map_err(io::Error::other)?;
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Arc::new(PipeHandle(handle)))
    }
}

fn read_overlapped(pipe: &PipeHandle, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: Uses a dedicated manual-reset event per overlapped read on valid `pipe.0`.
    unsafe {
        let event = CreateEventW(None, true, false, None).map_err(io::Error::other)?;
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut read = 0u32;
        let res = ReadFile(pipe.0, Some(buf), Some(&mut read), Some(&mut ov));
        if res.is_err() {
            if GetLastError() == ERROR_IO_PENDING {
                let wait = GetOverlappedResult(pipe.0, &ov, &mut read, true);
                let _ = CloseHandle(event);
                wait.map_err(io::Error::other)?;
                return Ok(read as usize);
            }
            let err = io::Error::last_os_error();
            let _ = CloseHandle(event);
            return Err(err);
        }
        let _ = CloseHandle(event);
        Ok(read as usize)
    }
}

fn write_overlapped_all(pipe: &PipeHandle, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        // SAFETY: Uses a dedicated manual-reset event per overlapped write on valid `pipe.0`.
        let written = unsafe {
            let event = CreateEventW(None, true, false, None).map_err(io::Error::other)?;
            let mut ov = OVERLAPPED {
                hEvent: event,
                ..Default::default()
            };
            let mut count = 0u32;
            let res = WriteFile(pipe.0, Some(data), Some(&mut count), Some(&mut ov));
            if res.is_err() {
                if GetLastError() == ERROR_IO_PENDING {
                    let wait = GetOverlappedResult(pipe.0, &ov, &mut count, true);
                    let _ = CloseHandle(event);
                    wait.map_err(io::Error::other)?;
                    count as usize
                } else {
                    let err = io::Error::last_os_error();
                    let _ = CloseHandle(event);
                    return Err(err);
                }
            } else {
                let _ = CloseHandle(event);
                count as usize
            }
        };
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "pipe write zero"));
        }
        data = &data[written..];
    }
    Ok(())
}

fn connect_or_start(
    pipe_name: &str,
    engine_path: Option<PathBuf>,
    ephemeral: bool,
) -> Result<Arc<PipeHandle>, String> {
    if let Ok(pipe) = open_overlapped_pipe(pipe_name) {
        return Ok(pipe);
    }
    let exe = resolve_engine_path(engine_path)
        .ok_or_else(|| "yap-engine.exe not found (build micchain-engine first)".to_string())?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--pipe")
        .arg(pipe_name)
        .arg("--exit-when-idle")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0);
    if ephemeral {
        cmd.arg("--ephemeral");
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed to launch {}: {err}", exe.display()))?;
    if !ephemeral {
        // Nothing else knows how an engine ended that could not say so itself.
        thread::spawn(move || {
            if let Ok(status) = child.wait()
                && !status.success()
            {
                note_engine_exit(child.id(), status.code().unwrap_or_default());
            }
        });
    }

    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Ok(pipe) = open_overlapped_pipe(pipe_name) {
            return Ok(pipe);
        }
        thread::sleep(Duration::from_millis(60));
    }
    Err(format!("timed out connecting to {pipe_name}"))
}

/// Adds a line about an engine that ended with an error to
/// `%LOCALAPPDATA%\MicChain\logs\engine-exits.log`.
fn note_engine_exit(pid: u32, code: i32) {
    use std::io::Write;
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let folder = PathBuf::from(local).join("MicChain").join("logs");
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let _ = std::fs::create_dir_all(&folder);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("engine-exits.log"))
    {
        let _ = writeln!(
            file,
            "unix {at}: engine {}, process {pid}, ended with code {code:#010x}",
            crate::update::VERSION
        );
    }
}

impl EngineClient {
    pub fn start(pipe_name: String, engine_path: Option<PathBuf>, ephemeral: bool) -> Self {
        let (tx, rx) = mpsc::channel::<OutboundCmd>();
        let client = Self {
            tx,
            events: Arc::default(),
            meters: Arc::default(),
            analysis: Arc::default(),
            headphone_analysis: Arc::default(),
            mixer_analysis: Arc::default(),
            connected: Arc::default(),
            closing: Arc::default(),
        };
        let shared = Shared {
            events: Arc::clone(&client.events),
            meters: Arc::clone(&client.meters),
            analysis: Arc::clone(&client.analysis),
            headphone_analysis: Arc::clone(&client.headphone_analysis),
            mixer_analysis: Arc::clone(&client.mixer_analysis),
            connected: Arc::clone(&client.connected),
            closing: Arc::clone(&client.closing),
        };
        thread::Builder::new()
            .name("yap-gpui-ipc".into())
            .spawn(move || {
                // The engine can go away (an update, a crash); reconnect until the window closes.
                let mut session = Instant::now();
                while !run_session(&pipe_name, engine_path.clone(), ephemeral, &rx, &shared) {
                    shared.connected.store(false, Ordering::Relaxed);
                    *shared.meters.lock().unwrap() = None;
                    *shared.analysis.lock().unwrap() = None;
                    *shared.headphone_analysis.lock().unwrap() = None;
                    *shared.mixer_analysis.lock().unwrap() = None;
                    // At once after a session that worked, as the user is silent
                    // until then; slower when the engine ends again and again.
                    let worked = session.elapsed() > Duration::from_secs(20);
                    thread::sleep(Duration::from_millis(if worked { 200 } else { 1200 }));
                    if shared.closing.load(Ordering::Relaxed) {
                        break;
                    }
                    session = Instant::now();
                }
            })
            .expect("spawn ipc thread");
        client
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn drain_events(&self) -> Vec<EngineEvent> {
        let mut guard = self.events.lock().unwrap();
        std::mem::take(&mut *guard)
    }

    pub fn read_meters(&self) -> MeterSnapshot {
        self.meters
            .lock()
            .unwrap()
            .as_ref()
            .map(MeterReader::read)
            .unwrap_or_default()
    }

    pub fn read_analysis(&self) -> Option<AnalysisFrame> {
        self.analysis
            .lock()
            .unwrap()
            .as_ref()
            .and_then(AnalysisReader::read)
    }

    /// The spectrum of the mixer channel last asked for with "channels.listen".
    pub fn read_mixer_analysis(&self) -> Option<AnalysisFrame> {
        self.mixer_analysis
            .lock()
            .unwrap()
            .as_ref()
            .and_then(AnalysisReader::read)
    }

    pub fn read_headphone_analysis(&self) -> Option<AnalysisFrame> {
        self.headphone_analysis
            .lock()
            .unwrap()
            .as_ref()
            .and_then(AnalysisReader::read)
    }

    /// Calls the engine; the answer arrives as [`EngineEvent::Reply`] with `tag`.
    pub fn request(&self, tag: &'static str, method: &str, params: Value) {
        let _ = self.tx.send(OutboundCmd::Call {
            method: method.to_string(),
            params,
            reply: Some(Pending::Tagged(tag)),
        });
    }

    pub fn send_fire_and_forget(&self, method: &str, params: Value) {
        let _ = self.tx.send(OutboundCmd::Call {
            method: method.to_string(),
            params,
            reply: None,
        });
    }

    pub fn call_async(&self, method: &str, params: Value) -> mpsc::Receiver<Result<Value, String>> {
        let (reply_tx, reply_rx) = mpsc::channel();
        let _ = self.tx.send(OutboundCmd::Call {
            method: method.to_string(),
            params,
            reply: Some(Pending::Channel(reply_tx)),
        });
        reply_rx
    }

    /// Has the engine stop its audio and exit, without starting another.
    /// Returns what waits until it is gone, for a background thread.
    pub fn shut_down(&self, pid: Option<u32>) -> impl FnOnce() -> bool + Send + use<> {
        self.closing.store(true, Ordering::Relaxed);
        // SAFETY: a handle that only allows waiting, closed below.
        let process =
            pid.and_then(|pid| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok());
        let process = process.map(|handle| handle.0 as isize);
        self.send_fire_and_forget("engine.shutdown", json!({}));
        move || {
            let Some(process) = process.map(|raw| HANDLE(raw as *mut _)) else {
                return true;
            };
            // SAFETY: the handle opened above, used once.
            unsafe {
                let gone = WaitForSingleObject(process, 15_000) == WAIT_OBJECT_0;
                let _ = CloseHandle(process);
                gone
            }
        }
    }

    pub fn start_audio(&self) {
        self.send_fire_and_forget("audio.start", json!({}));
    }

    pub fn stop_audio(&self) {
        self.send_fire_and_forget("audio.stop", json!({}));
    }

    pub fn set_muted(&self, muted: bool) {
        self.send_fire_and_forget("audio.configure", json!({ "muted": muted }));
    }

    pub fn embed_plugin_editor(
        &self,
        id: &str,
        parent_hwnd: isize,
        x: i32,
        y: i32,
    ) -> mpsc::Receiver<Result<Value, String>> {
        self.call_async(
            "plugins.embedEditor",
            json!({ "id": id, "parent": parent_hwnd as u64, "x": x, "y": y }),
        )
    }

    pub fn resize_plugin_editor(
        &self,
        id: &str,
        width: i32,
        height: i32,
    ) -> mpsc::Receiver<Result<Value, String>> {
        self.call_async(
            "plugins.resizeEditor",
            json!({ "id": id, "width": width, "height": height }),
        )
    }

    /// Moves an embedded editor to `(x, y)` and shows only its part inside
    /// `clip` (x, y, width, height), both in the parent's client pixels.
    pub fn place_plugin_editor(
        &self,
        id: &str,
        (x, y): (i32, i32),
        clip: (i32, i32, i32, i32),
        visible: bool,
    ) {
        self.send_fire_and_forget(
            "plugins.placeEditor",
            json!({
                "id": id, "x": x, "y": y, "visible": visible,
                "clipX": clip.0, "clipY": clip.1, "clipWidth": clip.2, "clipHeight": clip.3,
            }),
        );
    }

    pub fn close_embedded_plugin_editor(&self, id: &str) {
        self.send_fire_and_forget("plugins.closeEditor", json!({ "id": id, "embedded": true }));
    }
}

impl Drop for EngineClient {
    fn drop(&mut self) {
        let _ = self.tx.send(OutboundCmd::Shutdown);
    }
}

fn push_event(events: &Arc<Mutex<Vec<EngineEvent>>>, ev: EngineEvent) {
    events.lock().unwrap().push(ev);
}

/// What the IPC threads and the window share.
struct Shared {
    events: Arc<Mutex<Vec<EngineEvent>>>,
    meters: Arc<Mutex<Option<MeterReader>>>,
    analysis: Arc<Mutex<Option<AnalysisReader>>>,
    headphone_analysis: Arc<Mutex<Option<AnalysisReader>>>,
    mixer_analysis: Arc<Mutex<Option<AnalysisReader>>>,
    connected: Arc<AtomicBool>,
    /// The engine is not to be started again.
    closing: Arc<AtomicBool>,
}

/// One connection to the engine. Returns `true` once the window has closed,
/// `false` when the connection failed or was lost.
fn run_session(
    pipe_name: &str,
    engine_path: Option<PathBuf>,
    ephemeral: bool,
    rx: &mpsc::Receiver<OutboundCmd>,
    shared: &Shared,
) -> bool {
    let Shared {
        events,
        meters,
        analysis,
        headphone_analysis,
        mixer_analysis,
        connected,
        ..
    } = shared;
    let pipe = match connect_or_start(pipe_name, engine_path, ephemeral) {
        Ok(pipe) => pipe,
        Err(err) => {
            push_event(events, EngineEvent::Disconnected(err));
            return matches!(
                rx.try_recv(),
                Ok(OutboundCmd::Shutdown) | Err(mpsc::TryRecvError::Disconnected)
            );
        }
    };

    let pending: Arc<Mutex<HashMap<u64, Pending>>> = Arc::new(Mutex::new(HashMap::new()));
    let pending_reader = Arc::clone(&pending);
    let events_reader = Arc::clone(events);
    let alive = Arc::new(AtomicBool::new(true));
    let alive_reader = Arc::clone(&alive);
    let connected_reader = Arc::clone(connected);
    let pipe_reader = Arc::clone(&pipe);

    thread::Builder::new()
        .name("yap-gpui-ipc-read".into())
        .spawn(move || {
            let mut chunk = [0u8; 8192];
            let mut accum = Vec::<u8>::with_capacity(8192);
            loop {
                match read_overlapped(&pipe_reader, &mut chunk) {
                    Ok(0) => {
                        connected_reader.store(false, Ordering::Relaxed);
                        alive_reader.store(false, Ordering::Relaxed);
                        push_event(
                            &events_reader,
                            EngineEvent::Disconnected("Engine pipe closed".into()),
                        );
                        break;
                    }
                    Ok(n) => {
                        accum.extend_from_slice(&chunk[..n]);
                        while let Some(pos) = accum.iter().position(|&b| b == b'\n') {
                            let raw_line: Vec<u8> = accum.drain(..=pos).collect();
                            let Ok(line) = std::str::from_utf8(&raw_line) else {
                                continue;
                            };
                            let Ok(val) = serde_json::from_str::<Value>(line) else {
                                continue;
                            };
                            if let Some(id) = val.get("id").and_then(Value::as_u64) {
                                let sender = pending_reader.lock().unwrap().remove(&id);
                                if let Some(err) = val.get("error") {
                                    let msg = err
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("engine error")
                                        .to_string();
                                    match sender {
                                        Some(Pending::Channel(tx)) => {
                                            let _ = tx.send(Err(msg));
                                        }
                                        Some(Pending::Tagged(tag)) => push_event(
                                            &events_reader,
                                            EngineEvent::Reply { tag, result: Err(msg) },
                                        ),
                                        None => push_event(&events_reader, EngineEvent::Error(msg)),
                                    }
                                } else if let Some(result) = val.get("result") {
                                    if let Some(Pending::Channel(tx)) = sender {
                                        let _ = tx.send(Ok(result.clone()));
                                    } else if let Some(Pending::Tagged(tag)) = sender {
                                        push_event(
                                            &events_reader,
                                            EngineEvent::Reply { tag, result: Ok(result.clone()) },
                                        );
                                    } else if result.get("status").is_some()
                                        && result.get("settings").is_some()
                                        && let Ok(state) = serde_json::from_value::<EngineAudioState>(
                                            result.clone(),
                                        ) {
                                            push_event(
                                                &events_reader,
                                                EngineEvent::AudioState(state),
                                            );
                                        }
                                }
                            } else if let Some(ev) = val.get("event").and_then(Value::as_str) {
                                let data = val.get("data").cloned().unwrap_or(Value::Null);
                                match ev {
                                    "audio.state" => {
                                        if let Ok(state) =
                                            serde_json::from_value::<EngineAudioState>(data)
                                        {
                                            push_event(
                                                &events_reader,
                                                EngineEvent::AudioState(state),
                                            );
                                        }
                                    }
                                    "devices.changed" => {
                                        if let Some(list) = data.get("devices").cloned()
                                            && let Ok(devices) =
                                                serde_json::from_value::<Vec<AudioDeviceInfo>>(list)
                                            {
                                                push_event(
                                                    &events_reader,
                                                    EngineEvent::DevicesChanged(devices),
                                                );
                                            }
                                    }
                                    "hotkeys.pressed" => {
                                        if let Some(action) =
                                            data.get("action").and_then(Value::as_str)
                                        {
                                            let error = data
                                                .get("error")
                                                .and_then(Value::as_str)
                                                .map(str::to_owned);
                                            push_event(
                                                &events_reader,
                                                EngineEvent::Hotkey(action.to_owned(), error),
                                            );
                                        }
                                    }
                                    "plugins.editorSize" => {
                                        if let (Some(id), Some(w), Some(h)) = (
                                            data.get("id").and_then(Value::as_str),
                                            data.get("width").and_then(Value::as_i64),
                                            data.get("height").and_then(Value::as_i64),
                                        ) {
                                            push_event(
                                                &events_reader,
                                                EngineEvent::PluginEditorSize {
                                                    id: id.to_string(),
                                                    width: w as i32,
                                                    height: h as i32,
                                                },
                                            );
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    Err(err) => {
                        connected_reader.store(false, Ordering::Relaxed);
                        alive_reader.store(false, Ordering::Relaxed);
                        push_event(
                            &events_reader,
                            EngineEvent::Disconnected(format!("Pipe read error: {err}")),
                        );
                        break;
                    }
                }
            }
        })
        .expect("spawn ipc reader");

    let mut next_id = 1u64;
    let mut call_sync = |method: &str, params: Value| -> Result<Value, String> {
        let id = next_id;
        next_id += 1;
        let (tx, rx_reply) = mpsc::channel();
        pending.lock().unwrap().insert(id, Pending::Channel(tx));
        let msg = json!({ "id": id, "method": method, "params": params });
        let mut wire = serde_json::to_string(&msg).map_err(|e| e.to_string())?;
        wire.push('\n');
        write_overlapped_all(&pipe, wire.as_bytes()).map_err(|e| e.to_string())?;
        rx_reply
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| format!("{method} timed out: {e}"))?
    };

    let hello_val = match call_sync("engine.hello", json!({})) {
        Ok(v) => v,
        Err(err) => {
            push_event(events, EngineEvent::Disconnected(err));
            return false;
        }
    };
    let info: EngineInfo = serde_json::from_value(hello_val).unwrap_or(EngineInfo {
        version: "unknown".into(),
        pid: 0,
    });
    let devices: Vec<AudioDeviceInfo> = call_sync("devices.list", json!({}))
        .ok()
        .and_then(|v| v.get("devices").cloned())
        .and_then(|d| serde_json::from_value(d).ok())
        .unwrap_or_default();
    let state: EngineAudioState = call_sync("audio.getState", json!({}))
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let meter_name = call_sync("meters.open", json!({}))
        .ok()
        .and_then(|v| serde_json::from_value::<MeterDescriptor>(v).ok())
        .map(|d| d.name);
    if let Some(name) = &meter_name
        && let Ok(reader) = MeterReader::open(name)
    {
        *meters.lock().unwrap() = Some(reader);
    }
    for (method, slot) in [
        ("analysis.open", analysis),
        ("headphones.analysis", headphone_analysis),
        ("channels.analysis", mixer_analysis),
    ] {
        if let Some(reader) = call_sync(method, json!({}))
            .ok()
            .and_then(|v| serde_json::from_value::<MeterDescriptor>(v).ok())
            .and_then(|d| AnalysisReader::open(&d.name).ok())
        {
            *slot.lock().unwrap() = Some(reader);
        }
    }

    connected.store(true, Ordering::Relaxed);
    push_event(
        events,
        EngineEvent::Connected {
            info,
            devices,
            state,
        },
    );

    loop {
        let cmd = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(cmd) => cmd,
            Err(mpsc::RecvTimeoutError::Timeout) if alive.load(Ordering::Relaxed) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => return false,
            Err(mpsc::RecvTimeoutError::Disconnected) => return true,
        };
        let OutboundCmd::Call {
            method,
            params,
            reply,
        } = cmd
        else {
            return true;
        };
        let id = next_id;
        next_id += 1;
        if let Some(reply) = reply {
            pending.lock().unwrap().insert(id, reply);
        }
        let mut wire = json!({ "id": id, "method": method, "params": params }).to_string();
        wire.push('\n');
        if let Err(err) = write_overlapped_all(&pipe, wire.as_bytes()) {
            push_event(
                events,
                EngineEvent::Disconnected(format!("Pipe write error: {err}")),
            );
            return false;
        }
    }
}
