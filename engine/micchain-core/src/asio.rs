//! ASIO drivers: the interface audio interfaces such as Focusrite, RME or
//! Universal Audio offer for their lowest latency, alongside WASAPI.
//!
//! An ASIO driver is an in-process COM object listed under
//! `HKLM\SOFTWARE\ASIO`. Its interface is a plain C++ vtable whose layout is
//! fixed by the ASIO specification; it is declared here by hand. On 64-bit
//! Windows every method uses the standard x64 calling convention, with the
//! object as its first argument.
//!
//! The driver calls back from its own thread through four plain functions
//! that carry no context pointer, so a process can run one ASIO driver at a
//! time. [`AsioStream`] enforces that.

use std::ffi::{CStr, c_char, c_long, c_void};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CLSIDFromString, CoCreateInstance};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::core::{GUID, HSTRING, IUnknown, PWSTR, w};

/// `ASE_OK`, and `ASE_SUCCESS`, which `future` returns.
const ASE_OK: c_long = 0;
const ASE_SUCCESS: c_long = 0x3f48_47a0;

pub type AsioSampleType = c_long;
pub const ASIO_ST_INT16_LSB: AsioSampleType = 16;
pub const ASIO_ST_INT24_LSB: AsioSampleType = 17;
pub const ASIO_ST_INT32_LSB: AsioSampleType = 18;
pub const ASIO_ST_FLOAT32_LSB: AsioSampleType = 19;
pub const ASIO_ST_FLOAT64_LSB: AsioSampleType = 20;
/// 32-bit containers holding 16, 18, 20 or 24 bits, aligned to the low end.
pub const ASIO_ST_INT32_LSB16: AsioSampleType = 24;
pub const ASIO_ST_INT32_LSB18: AsioSampleType = 25;
pub const ASIO_ST_INT32_LSB20: AsioSampleType = 26;
pub const ASIO_ST_INT32_LSB24: AsioSampleType = 27;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct AsioSamples {
    pub hi: u32,
    pub lo: u32,
}

impl AsioSamples {
    pub fn value(self) -> u64 {
        (u64::from(self.hi) << 32) | u64::from(self.lo)
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ChannelInfo {
    channel: c_long,
    is_input: c_long,
    is_active: c_long,
    channel_group: c_long,
    sample_type: AsioSampleType,
    name: [c_char; 32],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BufferInfo {
    pub is_input: c_long,
    pub channel: c_long,
    pub buffers: [*mut c_void; 2],
}

#[repr(C)]
pub struct Callbacks {
    pub buffer_switch: unsafe extern "C" fn(index: c_long, direct: c_long),
    pub sample_rate_changed: unsafe extern "C" fn(rate: f64),
    pub message: unsafe extern "C" fn(
        selector: c_long,
        value: c_long,
        message: *mut c_void,
        opt: *mut f64,
    ) -> c_long,
    pub buffer_switch_time_info:
        unsafe extern "C" fn(params: *mut c_void, index: c_long, direct: c_long) -> *mut c_void,
}

/// The driver's vtable, in the order the ASIO specification fixes.
#[repr(C)]
struct Vtable {
    query_interface: unsafe extern "system" fn(*mut Raw, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut Raw) -> u32,
    release: unsafe extern "system" fn(*mut Raw) -> u32,
    init: unsafe extern "system" fn(*mut Raw, *mut c_void) -> c_long,
    get_driver_name: unsafe extern "system" fn(*mut Raw, *mut c_char),
    get_driver_version: unsafe extern "system" fn(*mut Raw) -> c_long,
    get_error_message: unsafe extern "system" fn(*mut Raw, *mut c_char),
    start: unsafe extern "system" fn(*mut Raw) -> c_long,
    stop: unsafe extern "system" fn(*mut Raw) -> c_long,
    get_channels: unsafe extern "system" fn(*mut Raw, *mut c_long, *mut c_long) -> c_long,
    get_latencies: unsafe extern "system" fn(*mut Raw, *mut c_long, *mut c_long) -> c_long,
    get_buffer_size: unsafe extern "system" fn(
        *mut Raw,
        *mut c_long,
        *mut c_long,
        *mut c_long,
        *mut c_long,
    ) -> c_long,
    can_sample_rate: unsafe extern "system" fn(*mut Raw, f64) -> c_long,
    get_sample_rate: unsafe extern "system" fn(*mut Raw, *mut f64) -> c_long,
    set_sample_rate: unsafe extern "system" fn(*mut Raw, f64) -> c_long,
    get_clock_sources: unsafe extern "system" fn(*mut Raw, *mut c_void, *mut c_long) -> c_long,
    set_clock_source: unsafe extern "system" fn(*mut Raw, c_long) -> c_long,
    get_sample_position:
        unsafe extern "system" fn(*mut Raw, *mut AsioSamples, *mut AsioSamples) -> c_long,
    get_channel_info: unsafe extern "system" fn(*mut Raw, *mut ChannelInfo) -> c_long,
    create_buffers: unsafe extern "system" fn(
        *mut Raw,
        *mut BufferInfo,
        c_long,
        c_long,
        *const Callbacks,
    ) -> c_long,
    dispose_buffers: unsafe extern "system" fn(*mut Raw) -> c_long,
    control_panel: unsafe extern "system" fn(*mut Raw) -> c_long,
    future: unsafe extern "system" fn(*mut Raw, c_long, *mut c_void) -> c_long,
    output_ready: unsafe extern "system" fn(*mut Raw) -> c_long,
}

#[repr(C)]
struct Raw {
    vtable: *const Vtable,
}

/// One registered ASIO driver.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverEntry {
    pub name: String,
    pub clsid: String,
}

/// Drivers registered under `HKLM\SOFTWARE\ASIO`, in registry order.
pub fn drivers() -> Vec<DriverEntry> {
    let mut found = Vec::new();
    // SAFETY: registry calls with buffers that outlive them; the key is closed below.
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\ASIO"),
            None,
            KEY_READ,
            &mut root,
        ) != ERROR_SUCCESS
        {
            return found;
        }
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            if RegEnumKeyExW(
                root,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            ) != ERROR_SUCCESS
            {
                break;
            }
            let name = String::from_utf16_lossy(&name[..length as usize]);
            let mut clsid = [0u16; 64];
            let mut bytes = (clsid.len() * 2) as u32;
            if RegGetValueW(
                root,
                &HSTRING::from(name.as_str()),
                w!("CLSID"),
                RRF_RT_REG_SZ,
                None,
                Some(clsid.as_mut_ptr().cast()),
                Some(&mut bytes),
            ) == ERROR_SUCCESS
            {
                let chars = (bytes as usize / 2).saturating_sub(1);
                found.push(DriverEntry {
                    name,
                    clsid: String::from_utf16_lossy(&clsid[..chars]),
                });
            }
        }
        let _ = RegCloseKey(root);
    }
    found
}

/// The registered driver that belongs to the same hardware as a WASAPI
/// endpoint, judged by name: "Analogue 1 + 2 (3- Focusrite USB Audio)" and
/// "Focusrite USB ASIO" share the words "Focusrite USB", which beats the one
/// word "Focusrite Thunderbolt ASIO" shares. "Mic | Line 1/2 (Audient EVO8)"
/// shares only "Audient" with "Audient USB Audio ASIO Driver", which is enough
/// while no other driver shares as much. A tie finds nothing.
pub fn driver_for_endpoint<'a>(
    endpoint_name: &str,
    drivers: &'a [DriverEntry],
) -> Option<&'a DriverEntry> {
    // The device part is in the last parentheses, after an optional "3- ".
    let device = endpoint_name
        .rsplit_once('(')
        .map_or(endpoint_name, |(_, rest)| rest.trim_end_matches(')'));
    let device = device
        .split_once("- ")
        .filter(|(prefix, _)| prefix.chars().all(|c| c.is_ascii_digit()))
        .map_or(device, |(_, rest)| rest);
    let words = |text: &str| -> Vec<String> {
        text.split_whitespace()
            .map(str::to_ascii_lowercase)
            .filter(|word| word != "asio" && word != "audio")
            .collect()
    };
    let device = words(device);
    let (_, found, tied) = drivers
        .iter()
        .map(|driver| {
            let common = words(&driver.name)
                .iter()
                .zip(&device)
                .take_while(|(a, b)| a == b)
                .count();
            (common, driver)
        })
        .filter(|(common, _)| *common >= 1)
        .fold(
            (0, None, false),
            |(best, found, tied), (common, driver)| match common.cmp(&best) {
                std::cmp::Ordering::Greater => (common, Some(driver), false),
                std::cmp::Ordering::Equal => (best, found, true),
                std::cmp::Ordering::Less => (best, found, tied),
            },
        );
    found.filter(|_| !tied)
}

/// What a driver reports about itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverInfo {
    pub name: String,
    pub version: i32,
    pub inputs: Vec<ChannelEntry>,
    pub outputs: Vec<ChannelEntry>,
    pub sample_rate: f64,
    pub min_buffer: i32,
    pub max_buffer: i32,
    pub preferred_buffer: i32,
    pub granularity: i32,
    /// Latencies the driver reports for its current buffer size, in samples.
    /// They include the buffer and the driver's own safety offsets.
    pub input_latency: i32,
    pub output_latency: i32,
}

/// Which of a driver's buffer sizes the input asks for. Smaller is less
/// delay; too small and the driver's thread cannot finish each buffer in
/// time, which is heard as clicks. A choice between speed and stability, so
/// it is the user's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BufferChoice {
    /// The driver's smallest size.
    Lowest,
    /// The driver's preferred size: what the interface's own control panel
    /// is set to. What yap always used before the choice existed.
    #[default]
    Balanced,
    /// The driver's largest size.
    Safe,
}

impl BufferChoice {
    /// From the shortest buffer to the longest.
    pub const ALL: [Self; 3] = [Self::Lowest, Self::Balanced, Self::Safe];
}

/// The buffer sizes a driver offers, in samples, made consistent: drivers
/// have been seen to report a preferred size outside their own range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferSizes {
    pub min: i32,
    pub preferred: i32,
    pub max: i32,
    /// The step between sizes the driver accepts; -1 means powers of two.
    pub granularity: i32,
}

impl BufferSizes {
    pub fn new(min: i32, preferred: i32, max: i32, granularity: i32) -> Self {
        let min = min.max(1);
        let max = max.max(min);
        Self {
            min,
            preferred: preferred.clamp(min, max),
            max,
            granularity,
        }
    }

    pub fn of(info: &DriverInfo) -> Self {
        Self::new(
            info.min_buffer,
            info.preferred_buffer,
            info.max_buffer,
            info.granularity,
        )
    }

    /// The size `choice` stands for. Each is one the driver itself reported,
    /// so it never has to be rounded to the driver's granularity.
    pub fn frames(&self, choice: BufferChoice) -> i32 {
        match choice {
            BufferChoice::Lowest => self.min,
            BufferChoice::Balanced => self.preferred,
            BufferChoice::Safe => self.max,
        }
    }

    /// The next choice up from `choice` that is actually a longer buffer, or
    /// `None` at the top. On a driver whose preferred size equals its
    /// smallest, one step up from Lowest is Safe.
    pub fn step_up(&self, choice: BufferChoice) -> Option<BufferChoice> {
        let now = self.frames(choice);
        BufferChoice::ALL
            .into_iter()
            .skip_while(|c| *c != choice)
            .find(|c| self.frames(*c) > now)
    }
}

/// The input's ASIO buffer: what the driver offers, what was asked for and
/// what that came to. Part of the capture stream's description whenever the
/// driver was opened, including when it was then not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferState {
    pub min: i32,
    pub preferred: i32,
    pub max: i32,
    pub granularity: i32,
    pub choice: BufferChoice,
    /// The size asked for, in samples.
    pub frames: i32,
    /// The next choice that is a longer buffer, for a suggestion when the
    /// input glitches; `None` at the longest.
    pub step_up: Option<BufferChoice>,
}

impl BufferState {
    pub fn new(sizes: BufferSizes, choice: BufferChoice) -> Self {
        Self {
            min: sizes.min,
            preferred: sizes.preferred,
            max: sizes.max,
            granularity: sizes.granularity,
            choice,
            frames: sizes.frames(choice),
            step_up: sizes.step_up(choice),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelEntry {
    pub name: String,
    pub sample_type: i32,
    pub group: i32,
}

/// A loaded, initialized driver.
pub struct Driver {
    raw: *mut Raw,
}

// SAFETY: the driver object is used from one thread at a time; the owner
// moves it to the stream thread before calling it there.
unsafe impl Send for Driver {}

impl Driver {
    /// Creates the driver object and initializes it. COM must be initialized
    /// on this thread. Fails when the driver is missing, or refuses (for
    /// example while another program uses the interface).
    pub fn open(entry: &DriverEntry) -> Result<Self, String> {
        // SAFETY: COM calls; the CLSID is also the interface ID, as ASIO hosts use it.
        unsafe {
            let clsid = CLSIDFromString(&HSTRING::from(entry.clsid.as_str()))
                .map_err(|e| format!("'{}' has an invalid CLSID: {e}", entry.name))?;
            let unknown: IUnknown = CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("'{}' could not be loaded: {}", entry.name, e.message()))?;
            let mut object = std::ptr::null_mut();
            let hr = windows::core::Interface::query(&unknown, &clsid, &mut object);
            if hr.is_err() || object.is_null() {
                return Err(format!("'{}' is not an ASIO driver", entry.name));
            }
            let driver = Self { raw: object.cast() };
            drop(unknown);
            // A window handle is optional; drivers that want one accept the desktop's.
            let window = windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow();
            if (driver.vt().init)(driver.raw, window.0) == 0 {
                return Err(format!(
                    "'{}' did not start: {}",
                    entry.name,
                    driver.error_message()
                ));
            }
            Ok(driver)
        }
    }

    fn vt(&self) -> &Vtable {
        // SAFETY: `raw` is a live driver object for as long as `self`.
        unsafe { &*(*self.raw).vtable }
    }

    fn error_message(&self) -> String {
        let mut text = [0 as c_char; 128];
        // SAFETY: the specification allows up to 124 characters.
        unsafe {
            (self.vt().get_error_message)(self.raw, text.as_mut_ptr());
            CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
        }
    }

    fn check(&self, what: &str, result: c_long) -> Result<(), String> {
        if result == ASE_OK || result == ASE_SUCCESS {
            Ok(())
        } else {
            Err(format!(
                "{what} failed ({result}): {}",
                self.error_message()
            ))
        }
    }

    pub fn info(&self) -> Result<DriverInfo, String> {
        // SAFETY: driver calls with out-parameters that outlive them.
        unsafe {
            let vt = self.vt();
            let mut name = [0 as c_char; 64];
            (vt.get_driver_name)(self.raw, name.as_mut_ptr());
            let (mut inputs, mut outputs) = (0, 0);
            self.check(
                "getChannels",
                (vt.get_channels)(self.raw, &mut inputs, &mut outputs),
            )?;
            let (mut min, mut max, mut preferred, mut granularity) = (0, 0, 0, 0);
            self.check(
                "getBufferSize",
                (vt.get_buffer_size)(
                    self.raw,
                    &mut min,
                    &mut max,
                    &mut preferred,
                    &mut granularity,
                ),
            )?;
            let mut rate = 0.0;
            self.check("getSampleRate", (vt.get_sample_rate)(self.raw, &mut rate))?;
            let (mut input_latency, mut output_latency) = (0, 0);
            // Valid only once buffers exist, on some drivers; zero otherwise.
            let _ = (vt.get_latencies)(self.raw, &mut input_latency, &mut output_latency);
            let channels = |count: c_long, input: bool| -> Vec<ChannelEntry> {
                (0..count)
                    .filter_map(|channel| self.channel(channel, input))
                    .collect()
            };
            Ok(DriverInfo {
                name: CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned(),
                version: (vt.get_driver_version)(self.raw),
                inputs: channels(inputs, true),
                outputs: channels(outputs, false),
                sample_rate: rate,
                min_buffer: min,
                max_buffer: max,
                preferred_buffer: preferred,
                granularity,
                input_latency,
                output_latency,
            })
        }
    }

    fn channel(&self, channel: c_long, input: bool) -> Option<ChannelEntry> {
        let mut info = ChannelInfo {
            channel,
            is_input: c_long::from(input),
            is_active: 0,
            channel_group: 0,
            sample_type: 0,
            name: [0; 32],
        };
        // SAFETY: the driver fills the struct it is given.
        unsafe {
            if (self.vt().get_channel_info)(self.raw, &mut info) != ASE_OK {
                return None;
            }
            Some(ChannelEntry {
                name: CStr::from_ptr(info.name.as_ptr())
                    .to_string_lossy()
                    .into_owned(),
                sample_type: info.sample_type,
                group: info.channel_group,
            })
        }
    }

    pub fn can_sample_rate(&self, rate: f64) -> bool {
        // SAFETY: plain driver call.
        unsafe { (self.vt().can_sample_rate)(self.raw, rate) == ASE_OK }
    }

    pub fn set_sample_rate(&self, rate: f64) -> Result<(), String> {
        // SAFETY: plain driver call.
        self.check("setSampleRate", unsafe {
            (self.vt().set_sample_rate)(self.raw, rate)
        })
    }

    /// Latencies for the buffers now created, in samples.
    pub fn latencies(&self) -> Result<(i32, i32), String> {
        let (mut input, mut output) = (0, 0);
        // SAFETY: out-parameters outlive the call.
        self.check("getLatencies", unsafe {
            (self.vt().get_latencies)(self.raw, &mut input, &mut output)
        })?;
        Ok((input, output))
    }

    /// # Safety
    /// `infos` must stay valid until [`Driver::dispose_buffers`], and the
    /// callbacks must be ready to run as soon as [`Driver::start`] is called.
    pub unsafe fn create_buffers(
        &self,
        infos: &mut [BufferInfo],
        frames: i32,
        callbacks: &'static Callbacks,
    ) -> Result<(), String> {
        // SAFETY: guaranteed by the caller.
        self.check("createBuffers", unsafe {
            (self.vt().create_buffers)(
                self.raw,
                infos.as_mut_ptr(),
                infos.len() as c_long,
                frames,
                callbacks,
            )
        })
    }

    pub fn dispose_buffers(&self) {
        // SAFETY: harmless when no buffers exist.
        unsafe {
            (self.vt().dispose_buffers)(self.raw);
        }
    }

    pub fn start(&self) -> Result<(), String> {
        // SAFETY: plain driver call.
        self.check("start", unsafe { (self.vt().start)(self.raw) })
    }

    pub fn stop(&self) {
        // SAFETY: plain driver call.
        unsafe {
            (self.vt().stop)(self.raw);
        }
    }

    /// Driver position and the system time it was reached at.
    pub fn sample_position(&self) -> Option<(u64, u64)> {
        let (mut position, mut stamp) = (AsioSamples::default(), AsioSamples::default());
        // SAFETY: out-parameters outlive the call.
        let result =
            unsafe { (self.vt().get_sample_position)(self.raw, &mut position, &mut stamp) };
        (result == ASE_OK).then(|| (position.value(), stamp.value()))
    }

    /// Tells the driver the output buffers are filled, when it supports that.
    pub fn output_ready(&self) -> bool {
        // SAFETY: plain driver call; drivers without it return an error.
        unsafe { (self.vt().output_ready)(self.raw) == ASE_OK }
    }

    pub fn control_panel(&self) {
        // SAFETY: plain driver call.
        unsafe {
            (self.vt().control_panel)(self.raw);
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: releases the reference `open` took.
        unsafe {
            (self.vt().release)(self.raw);
        }
    }
}

/// Only one driver may stream at a time; see the module documentation.
static STREAMING: Mutex<()> = Mutex::new(());

/// The state of the stream that runs now, for the callbacks.
static TARGET: AtomicPtr<StreamState> = AtomicPtr::new(std::ptr::null_mut());

/// The counters of the stream that runs now. Separate from [`TARGET`]
/// because driver messages can arrive while a buffer is being processed.
static COUNTERS: AtomicPtr<StreamCounters> = AtomicPtr::new(std::ptr::null_mut());

fn with_counters(f: impl FnOnce(&StreamCounters)) {
    let counters = COUNTERS.load(Ordering::Acquire);
    if !counters.is_null() {
        // SAFETY: the stream keeps the counters alive until COUNTERS is cleared.
        f(unsafe { &*counters });
    }
}

/// Real-time work for one ASIO buffer. Runs on the driver's thread: no
/// allocation, locks or blocking calls.
pub trait Process: Send {
    /// `inputs` holds one slice per requested input channel, `outputs` one per
    /// requested output channel, already zeroed. `now` is the performance
    /// counter in 100 ns units when the driver handed over the buffer.
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], now: Option<u64>);
}

/// Statistics a running stream keeps.
#[derive(Debug, Default)]
pub struct StreamCounters {
    pub buffers: AtomicU64,
    /// The driver asked to be reset, or its sample rate changed.
    pub reset_requested: AtomicBool,
    /// The driver reported that processing did not finish in time.
    pub overloads: AtomicU64,
}

struct StreamState {
    infos: Vec<BufferInfo>,
    types: Vec<AsioSampleType>,
    inputs: usize,
    frames: usize,
    input_samples: Vec<Vec<f32>>,
    output_samples: Vec<Vec<f32>>,
    handler: Box<dyn Process>,
    counters: Arc<StreamCounters>,
    driver: *mut Raw,
    output_ready: bool,
}

impl StreamState {
    /// # Safety
    /// Called by the driver with a buffer index it filled (inputs) and will
    /// play next (outputs).
    unsafe fn switch(&mut self, index: usize) {
        let now = now_100ns();
        let frames = self.frames;
        for (channel, info) in self.infos.iter().enumerate() {
            let data = info.buffers[index & 1];
            if data.is_null() {
                continue;
            }
            // SAFETY: each buffer holds `frames` samples of the channel's type.
            unsafe {
                if channel < self.inputs {
                    read_samples(
                        self.types[channel],
                        data,
                        &mut self.input_samples[channel][..frames],
                    );
                }
            }
        }
        let outputs_used = self.output_samples.len();
        {
            let mut inputs: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
            for (slot, samples) in inputs.iter_mut().zip(&self.input_samples) {
                *slot = &samples[..frames];
            }
            let mut outputs: [&mut [f32]; MAX_CHANNELS] = Default::default();
            for (slot, samples) in outputs.iter_mut().zip(self.output_samples.iter_mut()) {
                samples[..frames].fill(0.0);
                *slot = &mut samples[..frames];
            }
            self.handler
                .process(&inputs[..self.inputs], &mut outputs[..outputs_used], now);
        }
        for (offset, info) in self.infos[self.inputs..].iter().enumerate() {
            let data = info.buffers[index & 1];
            if !data.is_null() {
                // SAFETY: as above.
                unsafe {
                    write_samples(
                        self.types[self.inputs + offset],
                        &self.output_samples[offset][..frames],
                        data,
                    );
                }
            }
        }
        if self.output_ready {
            // SAFETY: the driver object outlives the stream state.
            unsafe {
                ((*(*self.driver).vtable).output_ready)(self.driver);
            }
        }
        self.counters.buffers.fetch_add(1, Ordering::Relaxed);
    }
}

/// Most channels one stream may use in each direction.
pub const MAX_CHANNELS: usize = 8;

unsafe extern "C" fn on_buffer_switch(index: c_long, _direct: c_long) {
    let state = TARGET.load(Ordering::Acquire);
    if !state.is_null() {
        // SAFETY: the state lives until TARGET is cleared, after the driver stops.
        unsafe { (*state).switch(index as usize) };
    }
}

unsafe extern "C" fn on_buffer_switch_time_info(
    params: *mut c_void,
    index: c_long,
    direct: c_long,
) -> *mut c_void {
    // SAFETY: same contract as the plain callback.
    unsafe { on_buffer_switch(index, direct) };
    params
}

unsafe extern "C" fn on_sample_rate_changed(_rate: f64) {
    with_counters(|counters| counters.reset_requested.store(true, Ordering::Relaxed));
}

unsafe extern "C" fn on_message(
    selector: c_long,
    value: c_long,
    _message: *mut c_void,
    _opt: *mut f64,
) -> c_long {
    const SELECTOR_SUPPORTED: c_long = 1;
    const ENGINE_VERSION: c_long = 2;
    const RESET_REQUEST: c_long = 3;
    const BUFFER_SIZE_CHANGE: c_long = 4;
    const RESYNC_REQUEST: c_long = 5;
    const LATENCIES_CHANGED: c_long = 6;
    const OVERLOAD: c_long = 15;
    match selector {
        SELECTOR_SUPPORTED => c_long::from(matches!(
            value,
            ENGINE_VERSION
                | RESET_REQUEST
                | BUFFER_SIZE_CHANGE
                | RESYNC_REQUEST
                | LATENCIES_CHANGED
                | OVERLOAD
        )),
        ENGINE_VERSION => 2,
        RESET_REQUEST | BUFFER_SIZE_CHANGE => {
            with_counters(|counters| counters.reset_requested.store(true, Ordering::Relaxed));
            1
        }
        RESYNC_REQUEST | LATENCIES_CHANGED => 1,
        OVERLOAD => {
            with_counters(|counters| {
                counters.overloads.fetch_add(1, Ordering::Relaxed);
            });
            1
        }
        _ => 0,
    }
}

static CALLBACKS: Callbacks = Callbacks {
    buffer_switch: on_buffer_switch,
    sample_rate_changed: on_sample_rate_changed,
    message: on_message,
    buffer_switch_time_info: on_buffer_switch_time_info,
};

/// Converts one channel buffer to `f32`.
///
/// # Safety
/// `data` must hold `out.len()` samples of `kind`.
unsafe fn read_samples(kind: AsioSampleType, data: *const c_void, out: &mut [f32]) {
    let n = out.len();
    // SAFETY: guaranteed by the caller.
    unsafe {
        match kind {
            ASIO_ST_FLOAT32_LSB => {
                out.copy_from_slice(std::slice::from_raw_parts(data.cast::<f32>(), n));
            }
            ASIO_ST_FLOAT64_LSB => {
                let source = std::slice::from_raw_parts(data.cast::<f64>(), n);
                for (o, s) in out.iter_mut().zip(source) {
                    *o = *s as f32;
                }
            }
            ASIO_ST_INT16_LSB => {
                let source = std::slice::from_raw_parts(data.cast::<i16>(), n);
                for (o, s) in out.iter_mut().zip(source) {
                    *o = f32::from(*s) / 32_768.0;
                }
            }
            ASIO_ST_INT24_LSB => {
                let bytes = std::slice::from_raw_parts(data.cast::<u8>(), n * 3);
                for (o, [a, b, c]) in out.iter_mut().zip(bytes.as_chunks::<3>().0) {
                    let value = i32::from_le_bytes([0, *a, *b, *c]) >> 8;
                    *o = value as f32 / 8_388_608.0;
                }
            }
            _ => {
                let scale = int32_scale(kind);
                let source = std::slice::from_raw_parts(data.cast::<i32>(), n);
                for (o, s) in out.iter_mut().zip(source) {
                    *o = (f64::from(*s) * scale) as f32;
                }
            }
        }
    }
}

/// Converts `f32` to one channel buffer, rounding and clamping.
///
/// # Safety
/// `data` must have room for `samples.len()` samples of `kind`.
unsafe fn write_samples(kind: AsioSampleType, samples: &[f32], data: *mut c_void) {
    let n = samples.len();
    // SAFETY: guaranteed by the caller.
    unsafe {
        match kind {
            ASIO_ST_FLOAT32_LSB => {
                std::slice::from_raw_parts_mut(data.cast::<f32>(), n).copy_from_slice(samples);
            }
            ASIO_ST_FLOAT64_LSB => {
                for (o, s) in std::slice::from_raw_parts_mut(data.cast::<f64>(), n)
                    .iter_mut()
                    .zip(samples)
                {
                    *o = f64::from(*s);
                }
            }
            ASIO_ST_INT16_LSB => {
                for (o, s) in std::slice::from_raw_parts_mut(data.cast::<i16>(), n)
                    .iter_mut()
                    .zip(samples)
                {
                    *o = (f64::from(*s) * 32_768.0)
                        .round()
                        .clamp(-32_768.0, 32_767.0) as i16;
                }
            }
            ASIO_ST_INT24_LSB => {
                let bytes = std::slice::from_raw_parts_mut(data.cast::<u8>(), n * 3);
                for (o, s) in bytes.as_chunks_mut::<3>().0.iter_mut().zip(samples) {
                    let value = (f64::from(*s) * 8_388_608.0)
                        .round()
                        .clamp(-8_388_608.0, 8_388_607.0) as i32;
                    o.copy_from_slice(&value.to_le_bytes()[..3]);
                }
            }
            _ => {
                let scale = 1.0 / int32_scale(kind);
                let max = scale - 1.0;
                for (o, s) in std::slice::from_raw_parts_mut(data.cast::<i32>(), n)
                    .iter_mut()
                    .zip(samples)
                {
                    *o = (f64::from(*s) * scale).round().clamp(-scale, max) as i32;
                }
            }
        }
    }
}

/// Value of one step of a 32-bit container, for the types that use one.
fn int32_scale(kind: AsioSampleType) -> f64 {
    let bits = match kind {
        ASIO_ST_INT32_LSB16 => 16,
        ASIO_ST_INT32_LSB18 => 18,
        ASIO_ST_INT32_LSB20 => 20,
        ASIO_ST_INT32_LSB24 => 24,
        _ => 32,
    };
    1.0 / f64::from(1u32 << (bits - 1))
}

/// Whether yap can read and write a sample type.
pub fn supported_type(kind: AsioSampleType) -> bool {
    matches!(
        kind,
        ASIO_ST_INT16_LSB
            | ASIO_ST_INT24_LSB
            | ASIO_ST_INT32_LSB
            | ASIO_ST_FLOAT32_LSB
            | ASIO_ST_FLOAT64_LSB
            | ASIO_ST_INT32_LSB16
            | ASIO_ST_INT32_LSB18
            | ASIO_ST_INT32_LSB20
            | ASIO_ST_INT32_LSB24
    )
}

/// The performance counter in 100 ns units, like the times WASAPI reports.
pub fn now_100ns() -> Option<u64> {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut count, mut frequency) = (0i64, 0i64);
    // SAFETY: valid out pointers.
    unsafe {
        QueryPerformanceCounter(&mut count).ok()?;
        QueryPerformanceFrequency(&mut frequency).ok()?;
    }
    (frequency > 0).then(|| (i128::from(count) * 10_000_000 / i128::from(frequency)) as u64)
}

/// How a stream runs.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamConfig {
    pub rate: f64,
    /// Frames per buffer.
    pub frames: i32,
    /// 0-based input and output channels to use.
    pub inputs: Vec<i32>,
    pub outputs: Vec<i32>,
}

/// A created (and, after [`AsioStream::start`], running) stream. Every call,
/// including drop, must happen on the thread that opened the driver.
pub struct AsioStream {
    driver: Driver,
    state: Box<StreamState>,
    counters: Arc<StreamCounters>,
    started: bool,
    /// Input and output latency for these buffers, in samples.
    pub latencies: (i32, i32),
    _exclusive: std::sync::MutexGuard<'static, ()>,
}

impl AsioStream {
    /// Sets the rate, checks the channels' sample types and creates buffers.
    pub fn create(
        driver: Driver,
        config: &StreamConfig,
        handler: Box<dyn Process>,
    ) -> Result<Self, String> {
        let exclusive = STREAMING
            .try_lock()
            .map_err(|_| "another ASIO stream is already running".to_owned())?;
        if config.inputs.len() > MAX_CHANNELS || config.outputs.len() > MAX_CHANNELS {
            return Err("too many ASIO channels".into());
        }
        let mut current = 0.0;
        // SAFETY: out-parameter outlives the call.
        unsafe { (driver.vt().get_sample_rate)(driver.raw, &mut current) };
        if current != config.rate {
            if !driver.can_sample_rate(config.rate) {
                return Err(format!("the ASIO driver cannot run at {} Hz", config.rate));
            }
            driver.set_sample_rate(config.rate)?;
        }
        let mut infos = Vec::new();
        let mut types = Vec::new();
        for (channels, input) in [(&config.inputs, true), (&config.outputs, false)] {
            for &channel in channels {
                let entry = driver
                    .channel(channel, input)
                    .ok_or_else(|| format!("the ASIO driver has no channel {channel}"))?;
                if !supported_type(entry.sample_type) {
                    return Err(format!(
                        "ASIO sample type {} is not supported",
                        entry.sample_type
                    ));
                }
                types.push(entry.sample_type);
                infos.push(BufferInfo {
                    is_input: c_long::from(input),
                    channel,
                    buffers: [std::ptr::null_mut(); 2],
                });
            }
        }
        let frames = config.frames.max(1) as usize;
        let counters = Arc::new(StreamCounters::default());
        let mut state = Box::new(StreamState {
            infos,
            types,
            inputs: config.inputs.len(),
            frames,
            input_samples: vec![vec![0.0; frames]; config.inputs.len()],
            output_samples: vec![vec![0.0; frames]; config.outputs.len()],
            handler,
            counters: Arc::clone(&counters),
            driver: driver.raw,
            output_ready: false,
        });
        // The callbacks find the state as soon as buffers exist; some drivers
        // send messages from createBuffers on.
        TARGET.store(&raw mut *state, Ordering::Release);
        COUNTERS.store(Arc::as_ptr(&counters).cast_mut(), Ordering::Release);
        // SAFETY: `state.infos` lives in the box until after dispose_buffers.
        if let Err(error) =
            unsafe { driver.create_buffers(&mut state.infos, config.frames, &CALLBACKS) }
        {
            TARGET.store(std::ptr::null_mut(), Ordering::Release);
            COUNTERS.store(std::ptr::null_mut(), Ordering::Release);
            return Err(error);
        }
        let latencies = driver.latencies().unwrap_or((0, 0));
        Ok(Self {
            driver,
            state,
            counters,
            started: false,
            latencies,
            _exclusive: exclusive,
        })
    }

    pub fn counters(&self) -> Arc<StreamCounters> {
        Arc::clone(&self.counters)
    }

    pub fn start(&mut self) -> Result<(), String> {
        // Asked once, before the callbacks run: drivers that support
        // outputReady play the outputs as soon as it is called.
        self.state.output_ready =
            self.state.infos.len() > self.state.inputs && self.driver.output_ready();
        self.driver.start()?;
        self.started = true;
        Ok(())
    }

    pub fn driver(&self) -> &Driver {
        &self.driver
    }
}

impl Drop for AsioStream {
    fn drop(&mut self) {
        if self.started {
            self.driver.stop();
        }
        self.driver.dispose_buffers();
        TARGET.store(std::ptr::null_mut(), Ordering::Release);
        COUNTERS.store(std::ptr::null_mut(), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(names: &[&str]) -> Vec<DriverEntry> {
        names
            .iter()
            .map(|name| DriverEntry {
                name: (*name).to_owned(),
                clsid: String::new(),
            })
            .collect()
    }

    #[test]
    fn an_endpoint_finds_the_driver_of_the_same_interface() {
        let drivers = entries(&[
            "ASIO Link Pro",
            "FL Studio ASIO",
            "Focusrite Thunderbolt ASIO",
            "Focusrite USB ASIO",
        ]);
        let found = |name| driver_for_endpoint(name, &drivers).map(|d| d.name.as_str());
        assert_eq!(
            found("Analogue 1 + 2 (3- Focusrite USB Audio)"),
            Some("Focusrite USB ASIO")
        );
        assert_eq!(
            found("Speakers (Focusrite USB Audio)"),
            Some("Focusrite USB ASIO")
        );
        assert_eq!(found("Microphone (Steam Streaming Microphone)"), None);
        assert_eq!(found("Analogue 1 + 2 (Focusrite Clarett)"), None, "a tie");
        assert_eq!(found("Microphone (USB Audio Device)"), None);
        let audient = entries(&["Audient USB Audio ASIO Driver", "Focusrite USB ASIO"]);
        assert_eq!(
            driver_for_endpoint("Mic | Line 1/2 (Audient EVO8)", &audient).map(|d| d.name.as_str()),
            Some("Audient USB Audio ASIO Driver")
        );
        assert_eq!(found("Speakers (Realtek(R) Audio)"), None);
    }

    #[test]
    fn the_choices_are_the_drivers_own_sizes_and_balanced_is_the_panels() {
        // What an EVO8-class driver reports: 16 to 4096, set to 64 in its panel.
        let sizes = BufferSizes::new(16, 64, 4096, -1);
        assert_eq!(sizes.frames(BufferChoice::Lowest), 16);
        assert_eq!(sizes.frames(BufferChoice::Balanced), 64);
        assert_eq!(sizes.frames(BufferChoice::Safe), 4096);
        assert_eq!(BufferChoice::default(), BufferChoice::Balanced);
    }

    #[test]
    fn one_step_up_is_the_next_longer_buffer() {
        let sizes = BufferSizes::new(32, 128, 1024, 32);
        assert_eq!(
            sizes.step_up(BufferChoice::Lowest),
            Some(BufferChoice::Balanced)
        );
        assert_eq!(
            sizes.step_up(BufferChoice::Balanced),
            Some(BufferChoice::Safe)
        );
        assert_eq!(sizes.step_up(BufferChoice::Safe), None);
        // A panel set to the smallest size: Balanced is no step at all.
        let smallest = BufferSizes::new(64, 64, 2048, 64);
        assert_eq!(
            smallest.step_up(BufferChoice::Lowest),
            Some(BufferChoice::Safe)
        );
        // A driver with one size has nowhere to go.
        let fixed = BufferSizes::new(256, 256, 256, 0);
        assert!(
            BufferChoice::ALL
                .iter()
                .all(|choice| fixed.step_up(*choice).is_none())
        );
    }

    #[test]
    fn inconsistent_sizes_are_made_usable() {
        let sizes = BufferSizes::new(0, 4096, 512, 0);
        assert_eq!((sizes.min, sizes.preferred, sizes.max), (1, 512, 512));
        let sizes = BufferSizes::new(256, 64, 128, 0);
        assert_eq!((sizes.min, sizes.preferred, sizes.max), (256, 256, 256));
    }

    #[test]
    fn the_buffer_state_says_what_was_asked_and_where_to_go_next() {
        let state = BufferState::new(BufferSizes::new(32, 128, 1024, 32), BufferChoice::Lowest);
        assert_eq!(state.frames, 32);
        assert_eq!(state.step_up, Some(BufferChoice::Balanced));
        let json = serde_json::to_value(state).unwrap();
        assert_eq!(json["choice"], "lowest");
        assert_eq!(json["stepUp"], "balanced");
        assert_eq!(json["preferred"], 128);
        let choice: BufferChoice = serde_json::from_str("\"safe\"").unwrap();
        assert_eq!(choice, BufferChoice::Safe);
    }
}
