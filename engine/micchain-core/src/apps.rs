//! Other apps' sound: which apps play audio, and capturing one app's sound
//! (its child processes included) through Windows' process loopback, which
//! Windows 10 version 2004 and later have. Also a second input: another
//! recording device, captured the same way in shared mode.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync, AudioSessionStateActive,
    AudioSessionStateInactive, DEVICE_STATE_ACTIVE, EDataFlow,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, eCapture, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{BLOB, CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HSTRING, Interface, PWSTR, Ref, implement};

use crate::com::{ComApartment, endpoint_id};
use crate::dsp::ENGINE_CHANNELS;
use crate::mix::SourceInput;

/// A process with an audio session on an active output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSession {
    pub pid: u32,
    /// Playing right now, rather than only having played. An app that keeps
    /// its stream open in silence is active too.
    pub active: bool,
    /// Heard right now, by Windows' meter of the session. With some drivers
    /// that is the meter of the whole device; an [`AppEar`] tells for sure.
    pub audible: bool,
    /// The devices its active sessions are on, by endpoint ID.
    pub devices: Vec<String>,
    /// The devices it has sessions on that are silent for now, likewise.
    pub idle_devices: Vec<String>,
}

/// Quieter than this, about -66 dB, is silence.
pub const SILENCE: f32 = 5e-4;

/// The processes with audio sessions on every active output, without the
/// system sounds. A process with several sessions is listed once.
pub fn sessions() -> Result<Vec<AudioSession>, String> {
    sessions_on(eRender)
}

/// The processes that record from an input, likewise.
pub fn recorders() -> Result<Vec<AudioSession>, String> {
    sessions_on(eCapture)
}

fn sessions_on(flow: EDataFlow) -> Result<Vec<AudioSession>, String> {
    let _apartment = ComApartment::enter()?;
    let windows = |what: &str, e: windows::core::Error| format!("{what}: {}", e.message());
    let mut found: Vec<AudioSession> = Vec::new();
    // SAFETY: COM calls on a thread in the multithreaded apartment.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| windows("no device enumerator", e))?;
        let devices = enumerator
            .EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)
            .map_err(|e| windows("could not list devices", e))?;
        for index in 0..devices.GetCount().unwrap_or(0) {
            let Ok(device) = devices.Item(index) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(list) = manager.GetSessionEnumerator() else {
                continue;
            };
            let id = endpoint_id(&device);
            for at in 0..list.GetCount().unwrap_or(0) {
                let Ok(session) = list.GetSession(at) else {
                    continue;
                };
                let Ok(session) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                // S_OK means the system sounds session.
                if session.IsSystemSoundsSession().0 == 0 {
                    continue;
                }
                let Ok(pid) = session.GetProcessId() else {
                    continue;
                };
                if pid == 0 {
                    continue;
                }
                let state = session.GetState();
                let active = state
                    .as_ref()
                    .is_ok_and(|state| *state == AudioSessionStateActive);
                let idle = state.is_ok_and(|state| state == AudioSessionStateInactive);
                let audible = active
                    && session
                        .cast::<IAudioMeterInformation>()
                        .and_then(|meter| meter.GetPeakValue())
                        .is_ok_and(|peak| peak > SILENCE);
                let at = found.iter().position(|s| s.pid == pid).unwrap_or_else(|| {
                    found.push(AudioSession {
                        pid,
                        active: false,
                        audible: false,
                        devices: Vec::new(),
                        idle_devices: Vec::new(),
                    });
                    found.len() - 1
                });
                let known = &mut found[at];
                known.active |= active;
                known.audible |= audible;
                let list = if active {
                    &mut known.devices
                } else {
                    &mut known.idle_devices
                };
                if let Some(id) = id
                    .as_ref()
                    .filter(|id| (active || idle) && !list.contains(id))
                {
                    list.push(id.clone());
                }
            }
        }
    }
    Ok(found)
}

/// The full path of a process's executable, when this process may read it.
pub fn process_image(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed below; the buffer outlives the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        result.ok()?;
        Some(String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

/// Signals a condition when Windows has finished activating the client.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activation(Arc<(Mutex<bool>, Condvar)>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activation_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let (done, signal) = &*self.0;
        *done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        signal.notify_all();
        Ok(())
    }
}

/// An audio client that records process `pid` and its children.
fn activate(pid: u32) -> Result<IAudioClient, String> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&raw mut params).cast(),
                    },
                },
            }),
        },
    };
    // The PROPVARIANT only points at `params`; it owns nothing to clear.
    let blob = ManuallyDrop::new(blob);
    let state = Arc::new((Mutex::new(false), Condvar::new()));
    let handler: IActivateAudioInterfaceCompletionHandler = Activation(Arc::clone(&state)).into();
    // SAFETY: `params` and `blob` outlive the activation, which is waited for below.
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*blob as *const PROPVARIANT),
            &handler,
        )
    }
    .map_err(|e| format!("Windows could not record that app ({})", e.message()))?;
    let (done, signal) = &*state;
    let guard = done
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (guard, _) = signal
        .wait_timeout_while(guard, Duration::from_secs(5), |done| !*done)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !*guard {
        return Err("Windows took too long to start recording that app".to_owned());
    }
    drop(guard);
    let mut result = windows::core::HRESULT(0);
    let mut client = None;
    // SAFETY: the operation has completed.
    unsafe { operation.GetActivateResult(&mut result, &mut client) }
        .map_err(|e| format!("Windows could not record that app ({})", e.message()))?;
    result
        .ok()
        .map_err(|e| format!("Windows could not record that app ({})", e.message()))?;
    client
        .ok_or("Windows did not return a recording client")?
        .cast::<IAudioClient>()
        .map_err(|e| e.message().to_string())
}

/// An audio client for the recording device `id`, in shared mode.
fn activate_device(id: &str) -> Result<IAudioClient, String> {
    let failed =
        |e: windows::core::Error| format!("Windows could not open that input ({})", e.message());
    // SAFETY: COM calls on a thread in the multithreaded apartment.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(failed)?;
        let device = enumerator.GetDevice(&HSTRING::from(id)).map_err(failed)?;
        device
            .Activate::<IAudioClient>(CLSCTX_ALL, None)
            .map_err(failed)
    }
}

/// What a capture records.
enum Target {
    /// A process and its children, through process loopback.
    Process(u32),
    /// A recording device, by endpoint ID.
    Device(String),
}

/// Where a capture's sound goes.
enum Sink {
    Mix(SourceInput),
    /// Only its peak, as the bits of a positive float: those sort as numbers.
    Peak(Arc<AtomicU32>),
}

impl Sink {
    fn push(&mut self, samples: &[f32]) {
        match self {
            Self::Mix(input) => {
                input.push(samples);
            }
            Self::Peak(peak) => {
                let loudest = samples.iter().fold(0.0f32, |top, s| top.max(s.abs()));
                peak.fetch_max(loudest.to_bits(), Ordering::Relaxed);
            }
        }
    }

    fn push_silence(&mut self, frames: usize) {
        if let Self::Mix(input) = self {
            input.push_silence(frames);
        }
    }
}

/// Listens to one app and its children, only for how loud they are.
pub struct AppEar {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    peak: Arc<AtomicU32>,
}

impl AppEar {
    /// Starts to listen, on a thread of its own; nothing here waits for Windows.
    pub fn open(pid: u32) -> Self {
        let ear = Self {
            stop: Arc::default(),
            done: Arc::default(),
            peak: Arc::default(),
        };
        let (stop, done) = (Arc::clone(&ear.stop), Arc::clone(&ear.done));
        let sink = Sink::Peak(Arc::clone(&ear.peak));
        let spawned = std::thread::Builder::new()
            .name("yap app level".into())
            .spawn(move || {
                let (ready, _) = mpsc::channel();
                let _ = record(Target::Process(pid), 48_000, sink, &stop, &ready);
                done.store(true, Ordering::Relaxed);
            });
        if spawned.is_err() {
            ear.done.store(true, Ordering::Relaxed);
        }
        ear
    }

    /// Whether it can still hear, or is about to: Windows before version 2004
    /// can't listen to one app.
    pub fn works(&self) -> bool {
        !self.done.load(Ordering::Relaxed)
    }

    /// The loudest sample since this was last asked.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }
}

impl Drop for AppEar {
    fn drop(&mut self) {
        // The thread ends by itself within a tenth of a second.
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Records one app's sound, or a second input, into a [`SourceInput`] until dropped.
pub struct AppCapture {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AppCapture {
    /// Starts recording process `pid` and its children as stereo at `rate`.
    /// Blocks until the recording runs or has failed.
    pub fn start(pid: u32, rate: u32, input: SourceInput) -> Result<Self, String> {
        Self::start_target(Target::Process(pid), rate, input)
    }

    /// Starts recording the input device `id` as stereo at `rate`: Windows
    /// converts its format, rate and channels (a mono input plays on both
    /// sides). Blocks until the recording runs or has failed.
    pub fn start_device(id: &str, rate: u32, input: SourceInput) -> Result<Self, String> {
        Self::start_target(Target::Device(id.to_owned()), rate, input)
    }

    fn start_target(target: Target, rate: u32, input: SourceInput) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready) = mpsc::channel();
        let thread = {
            let stop = Arc::clone(&stop);
            let done = Arc::clone(&done);
            let name = match target {
                Target::Process(_) => "yap app audio",
                Target::Device(_) => "yap second input",
            };
            std::thread::Builder::new()
                .name(name.into())
                .spawn(move || {
                    if let Err(error) = record(target, rate, Sink::Mix(input), &stop, &ready_tx) {
                        let _ = ready_tx.send(Err(error));
                    }
                    done.store(true, Ordering::Relaxed);
                })
                .map_err(|e| e.to_string())?
        };
        let capture = Self {
            stop,
            done,
            thread: Some(thread),
        };
        match ready.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(())) => Ok(capture),
            Ok(Err(error)) => Err(error),
            Err(_) => {
                capture.stop.store(true, Ordering::Relaxed);
                Err("Windows took too long to start recording that app".to_owned())
            }
        }
    }

    /// Whether it still records; it ends when the app's audio goes away for good.
    pub fn is_running(&self) -> bool {
        !self.done.load(Ordering::Relaxed)
    }
}

impl Drop for AppCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateEventW and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn record(
    target: Target,
    rate: u32,
    mut input: Sink,
    stop: &AtomicBool,
    ready: &mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    let _apartment = ComApartment::enter()?;
    let (client, loopback, what) = match &target {
        Target::Process(pid) => (activate(*pid)?, AUDCLNT_STREAMFLAGS_LOOPBACK, "that app"),
        Target::Device(id) => (activate_device(id)?, 0, "that input"),
    };
    let format = WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: ENGINE_CHANNELS as u16,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * 4 * ENGINE_CHANNELS as u32,
        nBlockAlign: 4 * ENGINE_CHANNELS as u16,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let failed = |what: &str, e: windows::core::Error| format!("{what} ({})", e.message());
    // SAFETY: COM calls on the thread that owns the client; the event outlives the stream.
    unsafe {
        // Process loopback takes any PCM format and converts to it; a shared
        // device converts from its mix format with AUTOCONVERTPCM.
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                loopback
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                200_000,
                0,
                &format,
                None,
            )
            .map_err(|e| failed(&format!("could not record {what}"), e))?;
        let event =
            Event(CreateEventW(None, false, false, None).map_err(|e| failed("no event", e))?);
        client
            .SetEventHandle(event.0)
            .map_err(|e| failed("no event", e))?;
        let service: IAudioCaptureClient = client
            .GetService()
            .map_err(|e| failed("no capture service", e))?;
        client
            .Start()
            .map_err(|e| failed(&format!("could not start recording {what}"), e))?;
        let _ = ready.send(Ok(()));
        while !stop.load(Ordering::Relaxed) {
            if WaitForSingleObject(event.0, 100) != WAIT_OBJECT_0 {
                continue;
            }
            loop {
                match service.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => {
                        let _ = client.Stop();
                        return Ok(());
                    }
                }
                let mut data = std::ptr::null_mut::<u8>();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if service
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .is_err()
                {
                    let _ = client.Stop();
                    return Ok(());
                }
                let count = frames as usize;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    input.push_silence(count);
                } else {
                    let samples =
                        std::slice::from_raw_parts(data.cast::<f32>(), count * ENGINE_CHANNELS);
                    input.push(samples);
                }
                let _ = service.ReleaseBuffer(frames);
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}
