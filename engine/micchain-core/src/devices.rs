//! Audio endpoint discovery over the Windows Core Audio (MMDevice + WASAPI) APIs.
//!
//! All COM objects live on one dedicated thread owned by [`DeviceService`], so
//! callers never have to think about apartments and no COM pointer crosses a
//! thread boundary. Callers talk to that thread through a channel.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioClient3, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    PKEY_AudioEngine_DeviceFormat, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eCommunications,
    eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{PCWSTR, implement};

use crate::com::{ComApartment, endpoint_id, friendly_name};

/// Direction of an audio endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DataFlow {
    /// Microphones and other inputs.
    Capture,
    /// Speakers, headphones, and the playback side of virtual cables.
    Render,
}

/// The shared-mode mix format the Windows audio engine runs this endpoint at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MixFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub float: bool,
}

/// Shared-mode engine periods reported by `IAudioClient3::GetSharedModeEnginePeriod`,
/// in frames of the mix format. `min_frames` is the smallest buffer the driver
/// lets a shared-mode client ask for, which bounds achievable latency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedPeriod {
    pub default_frames: u32,
    pub fundamental_frames: u32,
    pub min_frames: u32,
    pub max_frames: u32,
}

/// One active audio endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    /// Stable MMDevice endpoint ID; use this to refer to the device later.
    pub id: String,
    pub name: String,
    pub flow: DataFlow,
    /// Default device for the `eConsole` role (what most apps pick up).
    pub is_default: bool,
    /// Default device for the `eCommunications` role (what chat apps pick up).
    pub is_default_communications: bool,
    /// `None` when the endpoint could not be opened (for example, in exclusive use).
    pub mix_format: Option<MixFormat>,
    /// `None` when the endpoint could not be opened or does not expose `IAudioClient3`.
    pub shared_period: Option<SharedPeriod>,
}

#[derive(Debug, Clone)]
pub struct DeviceError {
    message: String,
}

impl DeviceError {
    fn new(context: &str, source: impl fmt::Display) -> Self {
        Self {
            message: format!("{context}: {source}"),
        }
    }
}

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DeviceError {}

enum Command {
    /// With whether a list from before is good enough while nothing changed.
    List(
        bool,
        mpsc::Sender<Result<Vec<AudioDevice>, DeviceError>>,
        Waiting,
    ),
    Shutdown,
}

/// Owns the device thread. Dropping the service unregisters the change
/// notification and joins the thread.
pub struct DeviceService {
    commands: mpsc::Sender<Command>,
    thread: Option<JoinHandle<()>>,
    /// Lists asked for and not answered yet.
    waiting: Arc<AtomicUsize>,
    /// A list took longer than [`LIST_LIMIT`].
    late: AtomicBool,
}

/// How long Windows' audio service may take to list the devices. Without a
/// limit a service that hangs would hold up everything that needs the list.
const LIST_LIMIT: Duration = Duration::from_secs(10);
/// How long [`DeviceService::recent`] trusts that Windows reports each change.
const RECENT: Duration = Duration::from_secs(30);

impl DeviceService {
    /// Starts the device thread.
    ///
    /// `on_change` is called from an arbitrary system thread whenever the set of
    /// endpoints, a default device, a device name, or a device format changes.
    /// Windows reports one logical change as a burst of calls, so callers should
    /// debounce before re-listing. The callback must return quickly and must not
    /// call back into this service.
    pub fn start(on_change: impl Fn() + Send + Sync + 'static) -> Result<Self, DeviceError> {
        let (commands, inbox) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(on_change);

        let thread = thread::Builder::new()
            .name("micchain-devices".into())
            .spawn(move || device_thread(inbox, ready_tx, on_change))
            .map_err(|e| DeviceError::new("failed to start the device thread", e))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                thread: Some(thread),
                waiting: Arc::default(),
                late: AtomicBool::new(false),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => Err(DeviceError::new(
                "device thread exited during startup",
                "no status reported",
            )),
        }
    }

    /// Lists active capture and render endpoints. Blocks while the device
    /// thread queries Windows (typically a few milliseconds per endpoint).
    pub fn list(&self) -> Result<Vec<AudioDevice>, DeviceError> {
        self.ask(false)
    }

    /// Like [`DeviceService::list`], but asks Windows again only when it said
    /// that a device changed, or after half a minute. For what looks all the
    /// time: opening every endpoint for its format costs a good 30 ms.
    pub fn recent(&self) -> Result<Vec<AudioDevice>, DeviceError> {
        self.ask(true)
    }

    fn ask(&self, recent: bool) -> Result<Vec<AudioDevice>, DeviceError> {
        let unanswered = || DeviceError::new("Windows' audio service", "it is not responding");
        if self.is_stuck() {
            return Err(unanswered());
        }
        self.late.store(false, Ordering::Release);
        let (reply_tx, reply_rx) = mpsc::channel();
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let waiting = Waiting(Arc::clone(&self.waiting));
        self.commands
            .send(Command::List(recent, reply_tx, waiting))
            .map_err(|_| DeviceError::new("device thread is not running", "send failed"))?;
        reply_rx
            .recv_timeout(LIST_LIMIT)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => {
                    self.late.store(true, Ordering::Release);
                    unanswered()
                }
                mpsc::RecvTimeoutError::Disconnected => {
                    DeviceError::new("device thread is not running", "no reply")
                }
            })?
    }

    /// Whether the device thread is still busy with a list that was given up on.
    fn is_stuck(&self) -> bool {
        self.late.load(Ordering::Acquire) && self.waiting.load(Ordering::Acquire) > 0
    }
}

/// Counts a list as waiting until it is answered.
struct Waiting(Arc<AtomicUsize>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for DeviceService {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if self.is_stuck() {
            return;
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[implement(IMMNotificationClient)]
struct ChangeNotifier {
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for ChangeNotifier_Impl {
    fn OnDeviceStateChanged(
        &self,
        _id: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }

    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        _flow: EDataFlow,
        _role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _id: &PCWSTR, key: &PROPERTYKEY) -> windows::core::Result<()> {
        // Endpoints change many properties we do not surface (levels, enhancements).
        // Only the ones that alter what `list` returns are worth a notification.
        if same_key(key, &PKEY_Device_FriendlyName) || same_key(key, &PKEY_AudioEngine_DeviceFormat)
        {
            (self.on_change)();
        }
        Ok(())
    }
}

fn same_key(a: &PROPERTYKEY, b: &PROPERTYKEY) -> bool {
    a.fmtid == b.fmtid && a.pid == b.pid
}

fn device_thread(
    inbox: mpsc::Receiver<Command>,
    ready: mpsc::Sender<Result<(), DeviceError>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
) {
    let _apartment = match ComApartment::enter() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = ready.send(Err(DeviceError::new("device thread", error)));
            return;
        }
    };

    // SAFETY: COM is initialized on this thread for the lifetime of `_apartment`.
    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(enumerator) => enumerator,
            Err(error) => {
                let _ = ready.send(Err(DeviceError::new(
                    "failed to create the device enumerator",
                    error,
                )));
                return;
            }
        };

    let changed = Arc::new(AtomicBool::new(false));
    let note = Arc::clone(&changed);
    let on_change = Arc::new(move || {
        note.store(true, Ordering::Release);
        on_change();
    });
    let notifier: IMMNotificationClient = ChangeNotifier { on_change }.into();
    // SAFETY: `notifier` stays alive until it is unregistered below.
    if let Err(error) = unsafe { enumerator.RegisterEndpointNotificationCallback(&notifier) } {
        let _ = ready.send(Err(DeviceError::new(
            "failed to register for device change notifications",
            error,
        )));
        return;
    }

    let _ = ready.send(Ok(()));

    let mut last: Option<(Instant, Vec<AudioDevice>)> = None;
    while let Ok(command) = inbox.recv() {
        match command {
            Command::List(recent, reply, waiting) => {
                // Before listing, so a change meanwhile counts the next time.
                let same = !changed.swap(false, Ordering::AcqRel);
                let known = last
                    .take()
                    .filter(|(at, _)| recent && same && at.elapsed() < RECENT);
                let known = match known {
                    Some(known) => Ok(known),
                    None => list_devices(&enumerator).map(|devices| (Instant::now(), devices)),
                };
                let devices = known.map(|(at, devices)| {
                    last = Some((at, devices.clone()));
                    devices
                });
                drop(waiting);
                let _ = reply.send(devices);
            }
            Command::Shutdown => break,
        }
    }

    // SAFETY: same enumerator and client that were registered above.
    unsafe {
        let _ = enumerator.UnregisterEndpointNotificationCallback(&notifier);
    }
}

fn list_devices(enumerator: &IMMDeviceEnumerator) -> Result<Vec<AudioDevice>, DeviceError> {
    let mut devices = Vec::new();
    for (flow, raw_flow) in [(DataFlow::Capture, eCapture), (DataFlow::Render, eRender)] {
        let default_id = default_endpoint_id(enumerator, raw_flow, eConsole);
        let default_communications_id = default_endpoint_id(enumerator, raw_flow, eCommunications);

        // SAFETY: COM calls on the thread that owns `enumerator`.
        let collection = unsafe { enumerator.EnumAudioEndpoints(raw_flow, DEVICE_STATE_ACTIVE) }
            .map_err(|e| DeviceError::new("failed to enumerate audio endpoints", e))?;
        let count = unsafe { collection.GetCount() }
            .map_err(|e| DeviceError::new("failed to count audio endpoints", e))?;

        for index in 0..count {
            // An endpoint can vanish between GetCount and Item; skip it rather
            // than failing the whole listing.
            let Ok(device) = (unsafe { collection.Item(index) }) else {
                continue;
            };
            let Some(id) = endpoint_id(&device) else {
                continue;
            };
            let (mix_format, shared_period) = stream_details(&device);
            devices.push(AudioDevice {
                name: friendly_name(&device).unwrap_or_else(|| "Unknown device".to_owned()),
                flow,
                is_default: default_id.as_deref() == Some(id.as_str()),
                is_default_communications: default_communications_id.as_deref()
                    == Some(id.as_str()),
                mix_format,
                shared_period,
                id,
            });
        }
    }
    Ok(devices)
}

fn default_endpoint_id(
    enumerator: &IMMDeviceEnumerator,
    flow: EDataFlow,
    role: ERole,
) -> Option<String> {
    // Fails with E_NOTFOUND when there is no endpoint for this flow.
    // SAFETY: COM call on the thread that owns `enumerator`.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }.ok()?;
    endpoint_id(&device)
}

/// Opens the endpoint just far enough to read its shared-mode format and
/// supported engine periods. Nothing is initialized or started.
fn stream_details(device: &IMMDevice) -> (Option<MixFormat>, Option<SharedPeriod>) {
    // SAFETY: COM calls on the device thread. `format` is CoTaskMemAlloc'd by
    // GetMixFormat, is valid until freed below, and may be unaligned.
    unsafe {
        let Ok(client) = device.Activate::<IAudioClient3>(CLSCTX_ALL, None) else {
            return (None, None);
        };
        let Ok(format) = client.GetMixFormat() else {
            return (None, None);
        };
        if format.is_null() {
            return (None, None);
        }

        let mix_format = read_mix_format(format);

        let (mut default_frames, mut fundamental_frames, mut min_frames, mut max_frames) =
            (0u32, 0u32, 0u32, 0u32);
        let shared_period = client
            .GetSharedModeEnginePeriod(
                format,
                &mut default_frames,
                &mut fundamental_frames,
                &mut min_frames,
                &mut max_frames,
            )
            .ok()
            .map(|()| SharedPeriod {
                default_frames,
                fundamental_frames,
                min_frames,
                max_frames,
            });

        CoTaskMemFree(Some(format.cast()));
        (Some(mix_format), shared_period)
    }
}

/// # Safety
/// `format` must point to a valid `WAVEFORMATEX`, followed by the rest of a
/// `WAVEFORMATEXTENSIBLE` when its tag says so.
pub(crate) unsafe fn read_mix_format(format: *const WAVEFORMATEX) -> MixFormat {
    // SAFETY: guaranteed by the caller; read_unaligned copes with the packed layout.
    unsafe {
        let base = format.read_unaligned();
        let tag = u32::from(base.wFormatTag);
        let float = if tag == WAVE_FORMAT_EXTENSIBLE
            && usize::from(base.cbSize)
                >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()
        {
            let extensible = format.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned();
            let sub_format = extensible.SubFormat;
            sub_format == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            tag == WAVE_FORMAT_IEEE_FLOAT
        };

        MixFormat {
            sample_rate: base.nSamplesPerSec,
            channels: base.nChannels,
            bits_per_sample: base.wBitsPerSample,
            float,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recent_list_is_the_same_one() {
        let service = DeviceService::start(|| {}).unwrap();
        // A PC without audio, such as the build server, has no list to compare.
        let Ok(asked) = service.list() else { return };
        let started = Instant::now();
        for _ in 0..200 {
            assert_eq!(service.recent().unwrap().len(), asked.len());
        }
        let each = started.elapsed() / 200;
        assert!(each < Duration::from_millis(5), "{each:?}");
    }

    #[test]
    fn device_serializes_with_the_wire_field_names() {
        let device = AudioDevice {
            id: "{0.0.1.00000000}.{guid}".into(),
            name: "Microphone (USB)".into(),
            flow: DataFlow::Capture,
            is_default: true,
            is_default_communications: false,
            mix_format: Some(MixFormat {
                sample_rate: 48_000,
                channels: 2,
                bits_per_sample: 32,
                float: true,
            }),
            shared_period: None,
        };

        let json = serde_json::to_value(&device).unwrap();

        assert_eq!(
            json,
            serde_json::json!({
                "id": "{0.0.1.00000000}.{guid}",
                "name": "Microphone (USB)",
                "flow": "capture",
                "isDefault": true,
                "isDefaultCommunications": false,
                "mixFormat": {
                    "sampleRate": 48000,
                    "channels": 2,
                    "bitsPerSample": 32,
                    "float": true
                },
                "sharedPeriod": null
            })
        );
    }

    /// Runs against the real audio stack. It asserts invariants that hold on
    /// any machine, including one with no audio endpoints at all.
    #[test]
    fn lists_real_endpoints_consistently() {
        let service = DeviceService::start(|| {}).expect("device service starts");
        let devices = service.list().expect("listing succeeds");

        for flow in [DataFlow::Capture, DataFlow::Render] {
            let of_flow: Vec<_> = devices.iter().filter(|d| d.flow == flow).collect();
            assert!(of_flow.iter().filter(|d| d.is_default).count() <= 1);
            assert!(
                of_flow
                    .iter()
                    .filter(|d| d.is_default_communications)
                    .count()
                    <= 1
            );
        }
        for device in &devices {
            assert!(!device.id.is_empty());
            assert!(!device.name.is_empty());
            if let Some(period) = &device.shared_period {
                assert!(period.min_frames <= period.default_frames);
                assert!(period.default_frames <= period.max_frames);
            }
        }
    }
}
