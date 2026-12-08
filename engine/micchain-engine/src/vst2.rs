//! VST2 plugins, presented to the rest of the engine as VST3 objects.
//!
//! A VST2 module exports one entry point that returns an `AEffect`: a C struct
//! of function pointers and counts. This module wraps it in the VST3
//! interfaces the host already uses (a one-class `IPluginFactory2`, and an
//! object that is `IComponent`, `IAudioProcessor` and `IEditController` at
//! once, with an `IPlugView` for its editor), so scanning, probing, the live
//! chain, editor windows, saved state and crash containment all work the same
//! for both formats.
//!
//! The ABI below is written from the publicly documented layout of `AEffect`
//! and its opcodes; no Steinberg VST2 SDK file is used.
//!
//! Threads: everything except `process` runs on the thread that created the
//! object (the plugin thread). Plugins call back into the host from any
//! thread; callbacks that would reach host objects only act on that thread.

use std::cell::{Cell, RefCell, UnsafeCell};
use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

// ---------------------------------------------------------------------------
// ABI
// ---------------------------------------------------------------------------

/// `'VstP'`, the first field of every `AEffect`.
const MAGIC: i32 = i32::from_be_bytes(*b"VstP");

type HostCallback = unsafe extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize;
pub(crate) type MainProc = unsafe extern "C" fn(HostCallback) -> *mut AEffect;
type DispatcherProc =
    unsafe extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize;
type ProcessProc = unsafe extern "C" fn(*mut AEffect, *mut *mut f32, *mut *mut f32, i32);
type ProcessDoubleProc = unsafe extern "C" fn(*mut AEffect, *mut *mut f64, *mut *mut f64, i32);
type SetParameterProc = unsafe extern "C" fn(*mut AEffect, i32, f32);
type GetParameterProc = unsafe extern "C" fn(*mut AEffect, i32) -> f32;

#[repr(C)]
pub(crate) struct AEffect {
    magic: i32,
    dispatcher: DispatcherProc,
    process: Option<ProcessProc>,
    set_parameter: SetParameterProc,
    get_parameter: GetParameterProc,
    num_programs: i32,
    num_params: i32,
    num_inputs: i32,
    num_outputs: i32,
    flags: i32,
    /// Reserved for the host: yap keeps a pointer to the instance's [`Shared`].
    host_data: isize,
    _reserved: isize,
    initial_delay: i32,
    _real_qualities: i32,
    _off_qualities: i32,
    _io_ratio: f32,
    _object: *mut c_void,
    _user: *mut c_void,
    unique_id: i32,
    _version: i32,
    process_replacing: Option<ProcessProc>,
    _process_double_replacing: Option<ProcessDoubleProc>,
    _future: [u8; 56],
}

#[repr(C)]
struct ERect {
    top: i16,
    left: i16,
    bottom: i16,
    right: i16,
}

#[repr(C)]
struct ParameterProperties {
    step_float: f32,
    small_step_float: f32,
    large_step_float: f32,
    label: [c_char; 64],
    flags: i32,
    min_integer: i32,
    max_integer: i32,
    step_integer: i32,
    large_step_integer: i32,
    short_label: [c_char; 8],
    display_index: i16,
    category: i16,
    parameters_in_category: i16,
    _reserved: i16,
    category_label: [c_char; 24],
    _future: [u8; 16],
}

#[repr(C)]
#[derive(Default)]
struct TimeInfo {
    sample_position: f64,
    sample_rate: f64,
    nanoseconds: f64,
    ppq_position: f64,
    tempo: f64,
    bar_start: f64,
    cycle_start: f64,
    cycle_end: f64,
    time_signature_numerator: i32,
    time_signature_denominator: i32,
    smpte_offset: i32,
    smpte_frame_rate: i32,
    samples_to_next_clock: i32,
    flags: i32,
}

mod op {
    pub const OPEN: i32 = 0;
    pub const CLOSE: i32 = 1;
    pub const GET_PARAM_LABEL: i32 = 6;
    pub const GET_PARAM_DISPLAY: i32 = 7;
    pub const GET_PARAM_NAME: i32 = 8;
    pub const SET_SAMPLE_RATE: i32 = 10;
    pub const SET_BLOCK_SIZE: i32 = 11;
    pub const MAINS_CHANGED: i32 = 12;
    pub const EDIT_GET_RECT: i32 = 13;
    pub const EDIT_OPEN: i32 = 14;
    pub const EDIT_CLOSE: i32 = 15;
    pub const EDIT_IDLE: i32 = 19;
    pub const GET_CHUNK: i32 = 23;
    pub const SET_CHUNK: i32 = 24;
    pub const GET_PLUG_CATEGORY: i32 = 35;
    pub const GET_EFFECT_NAME: i32 = 45;
    pub const GET_VENDOR_STRING: i32 = 47;
    pub const GET_PRODUCT_STRING: i32 = 48;
    pub const GET_PARAMETER_PROPERTIES: i32 = 56;
    pub const START_PROCESS: i32 = 71;
    pub const STOP_PROCESS: i32 = 72;
}

mod host_op {
    pub const AUTOMATE: i32 = 0;
    pub const VERSION: i32 = 1;
    pub const CURRENT_ID: i32 = 2;
    pub const IDLE: i32 = 3;
    pub const GET_TIME: i32 = 7;
    pub const IO_CHANGED: i32 = 13;
    pub const SIZE_WINDOW: i32 = 15;
    pub const GET_SAMPLE_RATE: i32 = 16;
    pub const GET_BLOCK_SIZE: i32 = 17;
    pub const GET_CURRENT_PROCESS_LEVEL: i32 = 23;
    pub const GET_AUTOMATION_STATE: i32 = 24;
    pub const GET_VENDOR_STRING: i32 = 32;
    pub const GET_PRODUCT_STRING: i32 = 33;
    pub const GET_VENDOR_VERSION: i32 = 34;
    pub const CAN_DO: i32 = 37;
    pub const GET_LANGUAGE: i32 = 38;
    pub const UPDATE_DISPLAY: i32 = 42;
    pub const BEGIN_EDIT: i32 = 43;
    pub const END_EDIT: i32 = 44;
}

const FLAG_HAS_EDITOR: i32 = 1 << 0;
const FLAG_CAN_REPLACING: i32 = 1 << 4;
const FLAG_PROGRAM_CHUNKS: i32 = 1 << 5;

const PARAMETER_IS_SWITCH: i32 = 1 << 0;
const PARAMETER_USES_INTEGER_MIN_MAX: i32 = 1 << 1;

const CATEGORY_SYNTH: isize = 2;
const CATEGORY_SHELL: isize = 10;

/// Parameters yap lists, the same limit as for VST3.
const MAX_PARAMETERS: i32 = 4096;
/// Channels yap passes a plugin; extra side-chain inputs get silence.
const MAX_CHANNELS: i32 = 64;
/// How often open editors get idle time, as VST2 editors expect.
const IDLE_MS: u32 = 30;

// ---------------------------------------------------------------------------
// Calling the plugin
// ---------------------------------------------------------------------------

/// # Safety
/// `effect` must be a live `AEffect`.
unsafe fn dispatch(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    data: *mut c_void,
    opt: f32,
) -> isize {
    // SAFETY: per the contract.
    unsafe { ((*effect).dispatcher)(effect, opcode, index, value, data, opt) }
}

/// Text a plugin writes into a buffer. Plugins often write more than the
/// documented 8 or 64 bytes, so the buffer is generous.
///
/// # Safety
/// `effect` must be a live `AEffect`.
unsafe fn dispatch_text(effect: *mut AEffect, opcode: i32, index: i32) -> String {
    let mut buffer = [0 as c_char; 512];
    // SAFETY: a writable, zeroed buffer.
    unsafe { dispatch(effect, opcode, index, 0, buffer.as_mut_ptr().cast(), 0.0) };
    buffer[buffer.len() - 1] = 0;
    // SAFETY: NUL-terminated above.
    unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .trim()
        .to_owned()
}

/// Starts one instance of the plugin and opens it.
///
/// # Safety
/// `entry` must be the module's VST2 entry point, and `shared` null or a
/// [`Shared`] that outlives the effect.
unsafe fn open_effect(entry: MainProc, shared: *const Shared) -> Result<*mut AEffect, String> {
    // SAFETY: (whole body) the documented start-up sequence of a VST2 plugin.
    unsafe {
        let effect = entry(host_callback);
        if effect.is_null() {
            return Err(
                "The VST2 plugin did not start. It may need its licence activated, or a file it uses is missing".into(),
            );
        }
        if (*effect).magic != MAGIC {
            return Err("No VST entry point: this file is not a VST plugin".into());
        }
        (*effect).host_data = shared as isize;
        dispatch(effect, op::OPEN, 0, 0, ptr::null_mut(), 0.0);
        Ok(effect)
    }
}

// ---------------------------------------------------------------------------
// Host callback
// ---------------------------------------------------------------------------

fn current_thread() -> u32 {
    // SAFETY: no preconditions.
    unsafe { GetCurrentThreadId() }
}

/// # Safety
/// Called by plugins with the arguments of the VST2 host callback.
unsafe extern "C" fn host_callback(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    data: *mut c_void,
    opt: f32,
) -> isize {
    // SAFETY: `host_data` is set by `open_effect` to a Shared that lives
    // until the effect is closed, or is zero.
    let shared = unsafe {
        (!effect.is_null())
            .then(|| (*effect).host_data as *const Shared)
            .filter(|shared| !shared.is_null())
            .map(|shared| &*shared)
    };
    match opcode {
        host_op::VERSION => 2400,
        host_op::CURRENT_ID => 0,
        host_op::IDLE => 1,
        host_op::GET_SAMPLE_RATE => shared.map_or(48_000, |s| {
            f32::from_bits(s.rate.load(Ordering::Relaxed)) as isize
        }),
        host_op::GET_BLOCK_SIZE => {
            shared.map_or(1024, |s| s.block.load(Ordering::Relaxed) as isize)
        }
        host_op::GET_TIME => shared.map_or(0, |s| s.time.get() as isize),
        host_op::GET_CURRENT_PROCESS_LEVEL => match shared {
            Some(s) if s.owner != current_thread() => 2,
            _ => 1,
        },
        host_op::GET_AUTOMATION_STATE => 1,
        host_op::GET_LANGUAGE => 1,
        host_op::GET_VENDOR_STRING | host_op::GET_PRODUCT_STRING => {
            if data.is_null() {
                return 0;
            }
            // SAFETY: the plugin passes a buffer of at least 64 bytes.
            unsafe { ptr::copy_nonoverlapping(c"yap".as_ptr(), data.cast(), 4) };
            1
        }
        host_op::GET_VENDOR_VERSION => 1000,
        host_op::CAN_DO => {
            if data.is_null() {
                return 0;
            }
            // SAFETY: the plugin passes a NUL-terminated string.
            let wanted = unsafe { CStr::from_ptr(data.cast()) }.to_bytes();
            match wanted {
                b"sendVstTimeInfo" | b"sizeWindow" | b"startStopProcess" | b"supplyIdle" => 1,
                _ => 0,
            }
        }
        _ => match shared {
            // Everything else reaches host objects, which live on the owner thread.
            Some(shared) if shared.owner == current_thread() => {
                shared.callback(opcode, index, value, opt)
            }
            _ => 0,
        },
    }
}

// ---------------------------------------------------------------------------
// Instance state
// ---------------------------------------------------------------------------

/// Audio buffers for channels yap does not use (side chains, extra outputs)
/// and the pointer arrays handed to the plugin.
#[derive(Default)]
struct Buffers {
    spare: Vec<f32>,
    max_frames: usize,
    inputs: Vec<*mut f32>,
    outputs: Vec<*mut f32>,
}

/// What one instance and its view share, and what the host callback reaches.
struct Shared {
    effect: Cell<*mut AEffect>,
    /// The thread that created the instance; the only one that may call host objects.
    owner: u32,
    handler: RefCell<Option<ComPtr<IComponentHandler>>>,
    frame: RefCell<Option<ComPtr<IPlugFrame>>>,
    /// The open view, not owned (the editor window holds it).
    view: Cell<*mut IPlugView>,
    /// Set while yap itself changes a parameter, so the plugin's echo is ignored.
    quiet: Cell<bool>,
    last_display_update: Cell<Option<Instant>>,
    rate: AtomicU32,
    block: AtomicI32,
    /// Read and written on the audio thread only, while processing.
    time: UnsafeCell<TimeInfo>,
    buffers: UnsafeCell<Buffers>,
    defaults: RefCell<Vec<f32>>,
    main_channels: (i32, i32),
}

impl Shared {
    fn effect(&self) -> Option<*mut AEffect> {
        let effect = self.effect.get();
        (!effect.is_null()).then_some(effect)
    }

    fn handler(&self) -> Option<ComPtr<IComponentHandler>> {
        self.handler.borrow().clone()
    }

    /// Host callbacks made on the owner thread that reach host objects.
    fn callback(&self, opcode: i32, index: i32, value: isize, opt: f32) -> isize {
        // SAFETY: (whole body) calls into host objects on their own thread.
        unsafe {
            match opcode {
                host_op::AUTOMATE => {
                    if !self.quiet.get()
                        && let Some(handler) = self.handler()
                        && index >= 0
                    {
                        handler.performEdit(index as u32, f64::from(opt));
                    }
                    1
                }
                host_op::BEGIN_EDIT => {
                    if let Some(handler) = self.handler() {
                        handler.beginEdit(index as u32);
                    }
                    1
                }
                host_op::END_EDIT => {
                    if let Some(handler) = self.handler() {
                        handler.endEdit(index as u32);
                    }
                    1
                }
                host_op::IO_CHANGED => {
                    if let Some(handler) = self.handler() {
                        handler.restartComponent(RestartFlags_::kLatencyChanged);
                    }
                    1
                }
                host_op::UPDATE_DISPLAY => {
                    // Some plugins call this many times a second; yap's
                    // controls reload all parameters for it, so at most twice.
                    let now = Instant::now();
                    let due = self
                        .last_display_update
                        .get()
                        .is_none_or(|last| now - last >= Duration::from_millis(500));
                    if due && let Some(handler) = self.handler() {
                        self.last_display_update.set(Some(now));
                        handler.restartComponent(RestartFlags_::kParamValuesChanged);
                    }
                    1
                }
                host_op::SIZE_WINDOW => {
                    let view = self.view.get();
                    let frame = self.frame.borrow().clone();
                    match frame {
                        Some(frame) if !view.is_null() && index > 0 && value > 0 => {
                            let mut rect = ViewRect {
                                left: 0,
                                top: 0,
                                right: index,
                                bottom: value as i32,
                            };
                            i32::from(frame.resizeView(view, &mut rect) == kResultTrue) as isize
                        }
                        _ => 0,
                    }
                }
                _ => 0,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Factory
// ---------------------------------------------------------------------------

/// What a VST2 module says about itself, read from one short-lived instance.
#[derive(Clone)]
struct Description {
    name: String,
    vendor: String,
    sub_categories: String,
    unique_id: i32,
}

pub(crate) struct Factory {
    entry: MainProc,
    description: Description,
}

impl Class for Factory {
    type Interfaces = (IPluginFactory2,);
}

/// A VST3 factory for the VST2 module whose entry point is `entry`. `module`
/// names the file, for plugins that do not name themselves.
///
/// # Safety
/// `entry` must be the VST2 entry point of a module that stays loaded while
/// the factory and every object it creates are alive.
pub(crate) unsafe fn factory(
    entry: MainProc,
    module: &Path,
) -> Result<ComPtr<IPluginFactory>, String> {
    // SAFETY: per the contract; the probe instance is closed before returning.
    let description = unsafe { describe(entry, module)? };
    ComWrapper::new(Factory { entry, description })
        .to_com_ptr::<IPluginFactory>()
        .ok_or_else(|| "VST2 factory".to_owned())
}

/// # Safety
/// As for [`factory`].
unsafe fn describe(entry: MainProc, module: &Path) -> Result<Description, String> {
    // SAFETY: (whole body) a VST2 instance opened and closed on this thread.
    unsafe {
        let effect = open_effect(entry, ptr::null())?;
        let category = dispatch(effect, op::GET_PLUG_CATEGORY, 0, 0, ptr::null_mut(), 0.0);
        let mut name = dispatch_text(effect, op::GET_EFFECT_NAME, 0);
        if name.is_empty() {
            name = dispatch_text(effect, op::GET_PRODUCT_STRING, 0);
        }
        let vendor = dispatch_text(effect, op::GET_VENDOR_STRING, 0);
        let (inputs, outputs, unique_id) = (
            (*effect).num_inputs,
            (*effect).num_outputs,
            (*effect).unique_id,
        );
        dispatch(effect, op::CLOSE, 0, 0, ptr::null_mut(), 0.0);
        if category == CATEGORY_SHELL {
            return Err(
                "is a VST2 shell (like WaveShell), which yap cannot open. Use its VST3 version instead".into(),
            );
        }
        let stem = module
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Description {
            name: catalog_name(&name, &stem, inputs, outputs),
            vendor,
            sub_categories: sub_categories(category, inputs).into(),
            unique_id,
        })
    }
}

/// The name the library lists. Builds of one plugin for different channel
/// layouts usually share a name, so the layout is added the way VST3 shells
/// name theirs ("Pro-C 2 Mono"), which groups them as variants of one plugin.
/// Side-chain builds keep the file's own suffix, since they are not variants
/// yap can tell apart by layout.
fn catalog_name(name: &str, stem: &str, inputs: i32, outputs: i32) -> String {
    let name = if name.is_empty() {
        stem.trim_end_matches("_x64")
    } else {
        name
    };
    let stem_lower = stem.to_ascii_lowercase();
    if stem_lower.contains("sc)") || stem_lower.contains("sidechain") {
        return format!("{name} (Side chain)");
    }
    let has_layout = [" mono", " stereo", " mono/stereo"]
        .iter()
        .any(|suffix| name.to_ascii_lowercase().ends_with(suffix));
    match (inputs, outputs) {
        _ if has_layout => name.to_owned(),
        (1, 1) => format!("{name} Mono"),
        (1, 2) => format!("{name} Mono/Stereo"),
        _ => name.to_owned(),
    }
}

/// VST3-style sub-categories from a VST2 plugin category.
fn sub_categories(category: isize, inputs: i32) -> &'static str {
    match category {
        CATEGORY_SYNTH if inputs == 0 => "Instrument|Synth",
        3 => "Fx|Analyzer",
        4 => "Fx|Mastering",
        5 => "Fx|Spatial",
        6 => "Fx|Reverb",
        7 => "Fx|Surround",
        8 => "Fx|Restoration",
        11 => "Fx|Generator",
        _ => "Fx",
    }
}

/// The 16-byte class ID yap gives a VST2 plugin: "VST2", then its unique ID.
fn class_id(unique_id: i32) -> TUID {
    let mut cid = [0 as c_char; 16];
    for (slot, byte) in cid
        .iter_mut()
        .zip(b"VST2".iter().chain(&unique_id.to_be_bytes()))
    {
        *slot = *byte as c_char;
    }
    cid
}

fn write_string128(target: *mut String128, text: &str) -> tresult {
    if target.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: the caller provides writable String128 storage.
    unsafe {
        *target = [0; 128];
        for (slot, unit) in (*target).iter_mut().take(127).zip(text.encode_utf16()) {
            *slot = unit;
        }
    }
    kResultOk
}

fn write_text<const N: usize>(target: &mut [c_char; N], text: &str) {
    target.fill(0);
    for (slot, byte) in target.iter_mut().take(N - 1).zip(text.bytes()) {
        *slot = byte as c_char;
    }
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        if info.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller passes writable storage.
        unsafe {
            *info = std::mem::zeroed();
            write_text(&mut (*info).vendor, &self.description.vendor);
        }
        kResultOk
    }

    unsafe fn countClasses(&self) -> int32 {
        1
    }

    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        if index != 0 || info.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller passes writable storage.
        unsafe {
            *info = std::mem::zeroed();
            (*info).cid = class_id(self.description.unique_id);
            (*info).cardinality = 0x7FFF_FFFF;
            write_text(&mut (*info).category, "Audio Module Class");
            write_text(&mut (*info).name, &self.description.name);
        }
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        object: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || iid.is_null() || object.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: (whole body) IDs are 16 bytes; `object` is writable.
        unsafe {
            *object = ptr::null_mut();
            if *cid.cast::<TUID>() != class_id(self.description.unique_id) {
                return kInvalidArgument;
            }
            let Ok(plugin) = Plugin::create(self.entry) else {
                return kResultFalse;
            };
            let wrapper = ComWrapper::new(plugin);
            let wanted = *iid.cast::<[u8; 16]>();
            let pointer = if wanted == IComponent::IID {
                wrapper
                    .to_com_ptr::<IComponent>()
                    .map(|p| p.into_raw().cast())
            } else if wanted == IAudioProcessor::IID {
                wrapper
                    .to_com_ptr::<IAudioProcessor>()
                    .map(|p| p.into_raw().cast())
            } else if wanted == IEditController::IID {
                wrapper
                    .to_com_ptr::<IEditController>()
                    .map(|p| p.into_raw().cast())
            } else {
                None
            };
            match pointer {
                Some(pointer) => {
                    *object = pointer;
                    kResultOk
                }
                None => kNoInterface,
            }
        }
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
        if index != 0 || info.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller passes writable storage.
        unsafe {
            *info = std::mem::zeroed();
            (*info).cid = class_id(self.description.unique_id);
            (*info).cardinality = 0x7FFF_FFFF;
            write_text(&mut (*info).category, "Audio Module Class");
            write_text(&mut (*info).name, &self.description.name);
            write_text(&mut (*info).subCategories, &self.description.sub_categories);
            write_text(&mut (*info).vendor, &self.description.vendor);
            write_text(&mut (*info).sdkVersion, "VST 2.4");
        }
        kResultOk
    }
}

// ---------------------------------------------------------------------------
// The plugin: component, processor and edit controller in one object
// ---------------------------------------------------------------------------

struct Plugin {
    shared: Rc<Shared>,
    active: Cell<bool>,
    processing: Cell<bool>,
}

impl Class for Plugin {
    type Interfaces = (IComponent, IAudioProcessor, IEditController);
}

/// Saved state: this prefix, a kind byte, then the plugin's chunk or its
/// parameter values as little-endian floats.
const STATE_MAGIC: &[u8; 4] = b"YV2S";
const STATE_CHUNK: u8 = 1;
const STATE_PARAMETERS: u8 = 2;

impl Plugin {
    /// # Safety
    /// As for [`factory`]; on the thread that will own the instance.
    unsafe fn create(entry: MainProc) -> Result<Self, String> {
        // The Shared must exist before the effect, which keeps a pointer to it.
        let mut shared = Rc::new(Shared {
            effect: Cell::new(ptr::null_mut()),
            owner: current_thread(),
            handler: RefCell::new(None),
            frame: RefCell::new(None),
            view: Cell::new(ptr::null_mut()),
            quiet: Cell::new(false),
            last_display_update: Cell::new(None),
            rate: AtomicU32::new(48_000f32.to_bits()),
            block: AtomicI32::new(1024),
            time: UnsafeCell::new(TimeInfo::default()),
            buffers: UnsafeCell::new(Buffers::default()),
            defaults: RefCell::new(Vec::new()),
            main_channels: (0, 0),
        });
        // SAFETY: the Rc's allocation does not move; the effect is closed
        // before it is freed (see Drop).
        let effect = unsafe { open_effect(entry, Rc::as_ptr(&shared))? };
        // SAFETY: a live, opened effect.
        let (inputs, outputs, count) = unsafe {
            (
                (*effect).num_inputs,
                (*effect).num_outputs,
                (*effect).num_params,
            )
        };
        let defaults = (0..count.clamp(0, MAX_PARAMETERS))
            // SAFETY: indices below the plugin's own count.
            .map(|index| unsafe { ((*effect).get_parameter)(effect, index) })
            .collect();
        let Some(inner) = Rc::get_mut(&mut shared) else {
            unreachable!("no other reference exists yet");
        };
        inner.effect.set(effect);
        inner.main_channels = (inputs.clamp(0, 2), outputs.clamp(0, 2));
        *inner.defaults.borrow_mut() = defaults;
        Ok(Self {
            shared,
            active: Cell::new(false),
            processing: Cell::new(false),
        })
    }

    fn parameter_count(&self) -> i32 {
        // SAFETY: a live effect.
        self.shared.effect().map_or(0, |effect| {
            unsafe { (*effect).num_params }.clamp(0, MAX_PARAMETERS)
        })
    }

    fn parameter(&self, id: u32) -> Option<(*mut AEffect, i32)> {
        let index = i32::try_from(id).ok()?;
        (index < self.parameter_count()).then(|| (self.shared.effect.get(), index))
    }

    fn state(&self) -> Option<Vec<u8>> {
        let effect = self.shared.effect()?;
        let mut state = STATE_MAGIC.to_vec();
        // SAFETY: (whole body) calls on a live effect on its own thread.
        unsafe {
            if (*effect).flags & FLAG_PROGRAM_CHUNKS != 0 {
                let mut chunk: *mut c_void = ptr::null_mut();
                let size = dispatch(effect, op::GET_CHUNK, 0, 0, (&raw mut chunk).cast(), 0.0);
                if size > 0 && !chunk.is_null() {
                    state.push(STATE_CHUNK);
                    state.extend_from_slice(std::slice::from_raw_parts(
                        chunk.cast::<u8>(),
                        size as usize,
                    ));
                    return Some(state);
                }
            }
            state.push(STATE_PARAMETERS);
            for index in 0..self.parameter_count() {
                state.extend_from_slice(&((*effect).get_parameter)(effect, index).to_le_bytes());
            }
        }
        Some(state)
    }

    fn set_state(&self, state: &[u8]) -> bool {
        let Some(effect) = self.shared.effect() else {
            return false;
        };
        let Some(rest) = state.strip_prefix(STATE_MAGIC) else {
            return false;
        };
        let Some((&kind, data)) = rest.split_first() else {
            return false;
        };
        self.shared.quiet.set(true);
        // SAFETY: (whole body) calls on a live effect on its own thread; the
        // chunk is only read during the call.
        let accepted = unsafe {
            match kind {
                STATE_CHUNK => {
                    let mut data = data.to_vec();
                    dispatch(
                        effect,
                        op::SET_CHUNK,
                        0,
                        data.len() as isize,
                        data.as_mut_ptr().cast(),
                        0.0,
                    );
                    true
                }
                STATE_PARAMETERS => {
                    let values = data.as_chunks::<4>().0;
                    for (index, bytes) in values
                        .iter()
                        .enumerate()
                        .take(self.parameter_count() as usize)
                    {
                        let value = f32::from_le_bytes(*bytes);
                        if value.is_finite() {
                            ((*effect).set_parameter)(effect, index as i32, value.clamp(0.0, 1.0));
                        }
                    }
                    true
                }
                _ => false,
            }
        };
        self.shared.quiet.set(false);
        accepted
    }

    fn deactivate(&self) {
        let Some(effect) = self.shared.effect() else {
            return;
        };
        // SAFETY: calls on a live effect on its own thread.
        unsafe {
            if self.processing.replace(false) {
                dispatch(effect, op::STOP_PROCESS, 0, 0, ptr::null_mut(), 0.0);
            }
            if self.active.replace(false) {
                dispatch(effect, op::MAINS_CHANGED, 0, 0, ptr::null_mut(), 0.0);
            }
        }
    }

    fn close(&self) {
        self.deactivate();
        let effect = self.shared.effect.replace(ptr::null_mut());
        if !effect.is_null() {
            // SAFETY: the effect is closed once; nothing calls it afterwards.
            unsafe { dispatch(effect, op::CLOSE, 0, 0, ptr::null_mut(), 0.0) };
        }
        self.shared.handler.borrow_mut().take();
        self.shared.frame.borrow_mut().take();
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_stream(stream: *mut IBStream) -> Option<Vec<u8>> {
    // SAFETY: the caller's stream, used for this call only.
    let stream = unsafe { ComRef::from_raw(stream) }?;
    let mut bytes = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let mut read = 0;
        // SAFETY: a writable buffer of the size given.
        let result =
            unsafe { stream.read(buffer.as_mut_ptr().cast(), buffer.len() as i32, &mut read) };
        if result != kResultOk || read <= 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read as usize]);
        if bytes.len() > 256 << 20 {
            return None;
        }
    }
    Some(bytes)
}

fn write_stream(stream: *mut IBStream, bytes: &mut [u8]) -> tresult {
    // SAFETY: the caller's stream, used for this call only.
    let Some(stream) = (unsafe { ComRef::from_raw(stream) }) else {
        return kInvalidArgument;
    };
    let mut written = 0;
    // SAFETY: a readable buffer of the size given.
    let result =
        unsafe { stream.write(bytes.as_mut_ptr().cast(), bytes.len() as i32, &mut written) };
    if result == kResultOk && written as usize == bytes.len() {
        kResultOk
    } else {
        kResultFalse
    }
}

impl IPluginBaseTrait for Plugin {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        // The effect was opened when the instance was created.
        if self.shared.effect().is_some() {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn terminate(&self) -> tresult {
        self.close();
        kResultOk
    }
}

impl IComponentTrait for Plugin {
    unsafe fn getControllerClassId(&self, _class_id: *mut TUID) -> tresult {
        // The component is its own edit controller.
        kNotImplemented
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }

    unsafe fn getBusCount(&self, media: MediaType, direction: BusDirection) -> int32 {
        if media != MediaTypes_::kAudio as MediaType {
            return 0;
        }
        let (inputs, outputs) = self.shared.main_channels;
        let channels = if direction == BusDirections_::kInput as BusDirection {
            inputs
        } else {
            outputs
        };
        i32::from(channels > 0)
    }

    unsafe fn getBusInfo(
        &self,
        media: MediaType,
        direction: BusDirection,
        index: int32,
        bus: *mut BusInfo,
    ) -> tresult {
        if bus.is_null() || index != 0 || unsafe { self.getBusCount(media, direction) } == 0 {
            return kInvalidArgument;
        }
        let (inputs, outputs) = self.shared.main_channels;
        let input = direction == BusDirections_::kInput as BusDirection;
        // SAFETY: the caller passes writable storage.
        unsafe {
            *bus = std::mem::zeroed();
            (*bus).mediaType = media;
            (*bus).direction = direction;
            (*bus).channelCount = if input { inputs } else { outputs };
            write_string128(&raw mut (*bus).name, if input { "Input" } else { "Output" });
            (*bus).busType = BusTypes_::kMain as BusType;
            (*bus).flags = BusInfo_::BusFlags_::kDefaultActive as u32;
        }
        kResultOk
    }

    unsafe fn getRoutingInfo(
        &self,
        _input: *mut RoutingInfo,
        _output: *mut RoutingInfo,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        _media: MediaType,
        _direction: BusDirection,
        _index: int32,
        _state: TBool,
    ) -> tresult {
        kResultOk
    }

    unsafe fn setActive(&self, state: TBool) -> tresult {
        let Some(effect) = self.shared.effect() else {
            return kResultFalse;
        };
        if state != 0 {
            if !self.active.replace(true) {
                // SAFETY: a live effect on its own thread.
                unsafe { dispatch(effect, op::MAINS_CHANGED, 0, 1, ptr::null_mut(), 0.0) };
            }
        } else {
            self.deactivate();
        }
        kResultOk
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        match read_stream(state) {
            Some(bytes) if self.set_state(&bytes) => kResultOk,
            _ => kResultFalse,
        }
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        match self.state() {
            Some(mut bytes) => write_stream(state, &mut bytes),
            None => kResultFalse,
        }
    }
}

fn arrangement(channels: i32) -> SpeakerArrangement {
    if channels == 1 {
        SpeakerArr::kMono
    } else {
        SpeakerArr::kStereo
    }
}

impl IAudioProcessorTrait for Plugin {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        input_count: int32,
        outputs: *mut SpeakerArrangement,
        output_count: int32,
    ) -> tresult {
        // VST2 plugins have fixed channel counts: only those are taken as asked.
        let (ins, outs) = self.shared.main_channels;
        let matches = |pointer: *mut SpeakerArrangement, count: int32, channels: i32| {
            // SAFETY: the caller passes `count` arrangements.
            count == i32::from(channels > 0)
                && (count == 0 || unsafe { *pointer } == arrangement(channels))
        };
        if matches(inputs, input_count, ins) && matches(outputs, output_count, outs) {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getBusArrangement(
        &self,
        direction: BusDirection,
        index: int32,
        value: *mut SpeakerArrangement,
    ) -> tresult {
        let (inputs, outputs) = self.shared.main_channels;
        let channels = if direction == BusDirections_::kInput as BusDirection {
            inputs
        } else {
            outputs
        };
        if value.is_null() || index != 0 || channels == 0 {
            return kInvalidArgument;
        }
        // SAFETY: checked non-null out pointer.
        unsafe { *value = arrangement(channels) };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as int32 {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        // SAFETY: a field of a live effect.
        self.shared
            .effect()
            .map_or(0, |effect| unsafe { (*effect).initial_delay }.max(0) as u32)
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        let Some(effect) = self.shared.effect() else {
            return kResultFalse;
        };
        if setup.is_null() || self.active.get() {
            return kResultFalse;
        }
        // SAFETY: (whole body) the caller's setup; the plugin is inactive, so
        // the audio thread does not use the buffers being replaced.
        unsafe {
            let setup = &*setup;
            let frames = setup.maxSamplesPerBlock.clamp(1, 1 << 16);
            let rate = setup.sampleRate as f32;
            self.shared.rate.store(rate.to_bits(), Ordering::Relaxed);
            self.shared.block.store(frames, Ordering::Relaxed);
            dispatch(effect, op::SET_SAMPLE_RATE, 0, 0, ptr::null_mut(), rate);
            dispatch(
                effect,
                op::SET_BLOCK_SIZE,
                0,
                frames as isize,
                ptr::null_mut(),
                0.0,
            );
            let inputs = (*effect).num_inputs.clamp(0, MAX_CHANNELS) as usize;
            let outputs = (*effect).num_outputs.clamp(0, MAX_CHANNELS) as usize;
            let buffers = &mut *self.shared.buffers.get();
            buffers.max_frames = frames as usize;
            buffers.spare = vec![0.0; (inputs + outputs) * frames as usize];
            buffers.inputs = vec![ptr::null_mut(); inputs];
            buffers.outputs = vec![ptr::null_mut(); outputs];
            let time = &mut *self.shared.time.get();
            *time = TimeInfo {
                sample_rate: f64::from(rate),
                tempo: 120.0,
                time_signature_numerator: 4,
                time_signature_denominator: 4,
                // Playing, with position, tempo and time signature valid.
                flags: (1 << 1) | (1 << 9) | (1 << 10) | (1 << 13),
                ..TimeInfo::default()
            };
        }
        kResultOk
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        let Some(effect) = self.shared.effect() else {
            return kResultFalse;
        };
        let on = state != 0;
        if self.processing.replace(on) != on {
            let opcode = if on {
                op::START_PROCESS
            } else {
                op::STOP_PROCESS
            };
            // SAFETY: a live effect on its own thread.
            unsafe { dispatch(effect, opcode, 0, 0, ptr::null_mut(), 0.0) };
        }
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let Some(effect) = self.shared.effect() else {
            return kResultFalse;
        };
        if data.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: (whole body) the caller's process data for this call; the
        // buffers and time info are only used by the audio thread while active.
        unsafe {
            let data = &mut *data;
            if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
                for index in 0..changes.getParameterCount() {
                    let Some(queue) = ComRef::from_raw(changes.getParameterData(index)) else {
                        continue;
                    };
                    let points = queue.getPointCount();
                    let (mut offset, mut value) = (0, 0.0);
                    if points > 0
                        && queue.getPoint(points - 1, &mut offset, &mut value) == kResultOk
                        && let Ok(id) = i32::try_from(queue.getParameterId())
                        && id < (*effect).num_params
                    {
                        ((*effect).set_parameter)(effect, id, value.clamp(0.0, 1.0) as f32);
                    }
                }
            }
            let buffers = &mut *self.shared.buffers.get();
            let frames = usize::try_from(data.numSamples).unwrap_or(0);
            if frames == 0 {
                return kResultOk;
            }
            if frames > buffers.max_frames {
                return kResultFalse;
            }
            let bus = |buses: *mut AudioBusBuffers, count: i32| -> &[*mut f32] {
                if buses.is_null() || count < 1 || (*buses).numChannels < 1 {
                    return &[];
                }
                let channels = (*buses).__field0.channelBuffers32;
                if channels.is_null() {
                    return &[];
                }
                std::slice::from_raw_parts(channels, (*buses).numChannels as usize)
            };
            let main_in = bus(data.inputs, data.numInputs);
            let main_out = bus(data.outputs, data.numOutputs);
            let max_frames = buffers.max_frames;
            let mut spare = buffers.spare.chunks_exact_mut(max_frames);
            for (channel, slot) in buffers.inputs.iter_mut().enumerate() {
                let buffer = spare.next().expect("a spare buffer per channel");
                *slot = match main_in.get(channel) {
                    Some(&pointer) if !pointer.is_null() => pointer,
                    _ => {
                        buffer[..frames].fill(0.0);
                        buffer.as_mut_ptr()
                    }
                };
            }
            for (channel, slot) in buffers.outputs.iter_mut().enumerate() {
                let buffer = spare.next().expect("a spare buffer per channel");
                *slot = match main_out.get(channel) {
                    Some(&pointer) if !pointer.is_null() => pointer,
                    _ => buffer.as_mut_ptr(),
                };
            }
            let time = &mut *self.shared.time.get();
            time.ppq_position =
                time.sample_position / time.sample_rate.max(1.0) * (time.tempo / 60.0);
            let (inputs, outputs) = (buffers.inputs.as_mut_ptr(), buffers.outputs.as_mut_ptr());
            // Some plugins leave channels they do not use unwritten (a mono
            // build's right side), and the old accumulating call adds to its
            // outputs: both need silence to start from.
            for &output in &buffers.outputs {
                std::slice::from_raw_parts_mut(output, frames).fill(0.0);
            }
            if (*effect).flags & FLAG_CAN_REPLACING != 0
                && let Some(process) = (*effect).process_replacing
            {
                process(effect, inputs, outputs, frames as i32);
            } else if let Some(process) = (*effect).process {
                process(effect, inputs, outputs, frames as i32);
            } else {
                return kResultFalse;
            }
            time.sample_position += frames as f64;
            if !data.outputs.is_null() && data.numOutputs > 0 {
                (*data.outputs).silenceFlags = 0;
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        0
    }
}

impl IEditControllerTrait for Plugin {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        // The component and controller are one object: nothing to sync.
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getParameterCount(&self) -> int32 {
        self.parameter_count()
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut Vst::ParameterInfo) -> tresult {
        let Some((effect, index)) = u32::try_from(index).ok().and_then(|id| self.parameter(id))
        else {
            return kInvalidArgument;
        };
        if info.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: (whole body) calls on a live effect; writable out storage.
        unsafe {
            let title = dispatch_text(effect, op::GET_PARAM_NAME, index);
            let units = dispatch_text(effect, op::GET_PARAM_LABEL, index);
            let mut properties: ParameterProperties = std::mem::zeroed();
            let step_count = if dispatch(
                effect,
                op::GET_PARAMETER_PROPERTIES,
                index,
                0,
                (&raw mut properties).cast(),
                0.0,
            ) == 1
            {
                if properties.flags & PARAMETER_IS_SWITCH != 0 {
                    1
                } else if properties.flags & PARAMETER_USES_INTEGER_MIN_MAX != 0 {
                    (properties.max_integer - properties.min_integer).clamp(0, 1000)
                } else {
                    0
                }
            } else {
                0
            };
            *info = std::mem::zeroed();
            (*info).id = index as u32;
            write_string128(&raw mut (*info).title, &title);
            write_string128(&raw mut (*info).shortTitle, &title);
            write_string128(&raw mut (*info).units, &units);
            (*info).stepCount = step_count;
            (*info).defaultNormalizedValue = self
                .shared
                .defaults
                .borrow()
                .get(index as usize)
                .map_or(0.0, |&value| f64::from(value));
            (*info).flags = ParameterInfo_::ParameterFlags_::kCanAutomate;
        }
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        id: ParamID,
        value: ParamValue,
        string: *mut String128,
    ) -> tresult {
        let Some((effect, index)) = self.parameter(id) else {
            return kInvalidArgument;
        };
        // SAFETY: calls on a live effect on its own thread.
        let current = unsafe { f64::from(((*effect).get_parameter)(effect, index)) };
        // VST2 only describes the current value.
        let text = if (current - value).abs() < 1e-5 {
            // SAFETY: as above.
            let (display, label) = unsafe {
                (
                    dispatch_text(effect, op::GET_PARAM_DISPLAY, index),
                    dispatch_text(effect, op::GET_PARAM_LABEL, index),
                )
            };
            if label.is_empty() || display.is_empty() {
                display
            } else {
                format!("{display} {label}")
            }
        } else {
            format!("{:.0}%", value * 100.0)
        };
        write_string128(string, &text)
    }

    unsafe fn getParamValueByString(
        &self,
        _id: ParamID,
        _string: *mut TChar,
        _value: *mut ParamValue,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn plainParamToNormalized(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        // SAFETY: a live effect on its own thread.
        self.parameter(id).map_or(0.0, |(effect, index)| {
            f64::from(unsafe { ((*effect).get_parameter)(effect, index) })
        })
    }

    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        let Some((effect, index)) = self.parameter(id) else {
            return kInvalidArgument;
        };
        if !value.is_finite() {
            return kInvalidArgument;
        }
        self.shared.quiet.set(true);
        // SAFETY: a live effect. VST2 plugins take parameter changes from the UI thread.
        unsafe { ((*effect).set_parameter)(effect, index, value.clamp(0.0, 1.0) as f32) };
        self.shared.quiet.set(false);
        kResultOk
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        // SAFETY: a handler from the host, or null; the ComPtr adds a reference.
        *self.shared.handler.borrow_mut() =
            unsafe { ComRef::from_raw(handler) }.map(|h| h.to_com_ptr());
        kResultOk
    }

    unsafe fn createView(&self, _name: FIDString) -> *mut IPlugView {
        let Some(effect) = self.shared.effect() else {
            return ptr::null_mut();
        };
        // SAFETY: a field of a live effect.
        if unsafe { (*effect).flags } & FLAG_HAS_EDITOR == 0 || !self.shared.view.get().is_null() {
            return ptr::null_mut();
        }
        let view = ComWrapper::new(View {
            shared: Rc::clone(&self.shared),
            open: Cell::new(false),
        });
        match view.to_com_ptr::<IPlugView>() {
            Some(pointer) => {
                self.shared.view.set(pointer.as_ptr());
                pointer.into_raw()
            }
            None => ptr::null_mut(),
        }
    }
}

// ---------------------------------------------------------------------------
// Editor
// ---------------------------------------------------------------------------

struct View {
    shared: Rc<Shared>,
    open: Cell<bool>,
}

impl Class for View {
    type Interfaces = (IPlugView,);
}

thread_local! {
    /// Effects with an open editor, which get idle time from a thread timer.
    static IDLING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static IDLE_TIMER: Cell<usize> = const { Cell::new(0) };
}

unsafe extern "system" fn idle(_: windows::Win32::Foundation::HWND, _: u32, _: usize, _: u32) {
    let effects = IDLING.with(|idling| idling.borrow().clone());
    for effect in effects {
        // The list may change while an editor runs; only call ones still open.
        if IDLING.with(|idling| idling.borrow().contains(&effect)) {
            // SAFETY: effects leave the list before they are closed.
            unsafe {
                dispatch(
                    effect as *mut AEffect,
                    op::EDIT_IDLE,
                    0,
                    0,
                    ptr::null_mut(),
                    0.0,
                )
            };
        }
    }
}

fn start_idle(effect: *mut AEffect) {
    IDLING.with(|idling| idling.borrow_mut().push(effect as usize));
    if IDLE_TIMER.get() == 0 {
        // SAFETY: a thread timer with a callback, on this thread's message loop.
        IDLE_TIMER.set(unsafe { SetTimer(None, 0, IDLE_MS, Some(idle)) });
    }
}

fn stop_idle(effect: *mut AEffect) {
    let empty = IDLING.with(|idling| {
        let mut idling = idling.borrow_mut();
        idling.retain(|&other| other != effect as usize);
        idling.is_empty()
    });
    let timer = IDLE_TIMER.get();
    if empty && timer != 0 {
        // SAFETY: the timer this thread set.
        unsafe {
            let _ = KillTimer(None, timer);
        }
        IDLE_TIMER.set(0);
    }
}

impl View {
    fn size(&self) -> Option<(i32, i32)> {
        let effect = self.shared.effect()?;
        let mut rect: *mut ERect = ptr::null_mut();
        // SAFETY: the plugin points `rect` at its own storage.
        unsafe {
            dispatch(effect, op::EDIT_GET_RECT, 0, 0, (&raw mut rect).cast(), 0.0);
            let rect = rect.as_ref()?;
            let size = (
                i32::from(rect.right - rect.left),
                i32::from(rect.bottom - rect.top),
            );
            (size.0 > 0 && size.1 > 0).then_some(size)
        }
    }

    fn close(&self) {
        if self.open.replace(false)
            && let Some(effect) = self.shared.effect()
        {
            stop_idle(effect);
            // SAFETY: a live effect whose editor is open.
            unsafe { dispatch(effect, op::EDIT_CLOSE, 0, 0, ptr::null_mut(), 0.0) };
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.close();
        self.shared.view.set(ptr::null_mut());
    }
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
        // SAFETY: a NUL-terminated platform type string.
        if !kind.is_null() && unsafe { CStr::from_ptr(kind) } == c"HWND" {
            kResultTrue
        } else {
            kResultFalse
        }
    }

    unsafe fn attached(&self, parent: *mut c_void, _kind: FIDString) -> tresult {
        let Some(effect) = self.shared.effect() else {
            return kResultFalse;
        };
        if parent.is_null() || self.open.get() {
            return kInvalidArgument;
        }
        // SAFETY: the parent window outlives the editor (removed() comes first).
        unsafe { dispatch(effect, op::EDIT_OPEN, 0, 0, parent, 0.0) };
        self.open.set(true);
        start_idle(effect);
        kResultOk
    }

    unsafe fn removed(&self) -> tresult {
        self.close();
        kResultOk
    }

    unsafe fn onWheel(&self, _distance: f32) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyDown(&self, _key: char16, _code: int16, _modifiers: int16) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyUp(&self, _key: char16, _code: int16, _modifiers: int16) -> tresult {
        kResultFalse
    }

    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        match (self.size(), size.is_null()) {
            (Some((width, height)), false) => {
                // SAFETY: checked non-null out pointer.
                unsafe {
                    *size = ViewRect {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    };
                }
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn onSize(&self, _size: *mut ViewRect) -> tresult {
        kResultOk
    }

    unsafe fn onFocus(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        // SAFETY: a frame from the host, or null; the ComPtr adds a reference.
        *self.shared.frame.borrow_mut() =
            unsafe { ComRef::from_raw(frame) }.map(|f| f.to_com_ptr());
        kResultOk
    }

    unsafe fn canResize(&self) -> tresult {
        kResultFalse
    }

    unsafe fn checkSizeConstraint(&self, _rect: *mut ViewRect) -> tresult {
        kResultFalse
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_builds_group_as_variants() {
        assert_eq!(
            catalog_name("Pro-C 2", "FabFilter Pro-C 2 (Mono)", 1, 1),
            "Pro-C 2 Mono"
        );
        assert_eq!(
            catalog_name("Pro-C 2", "FabFilter Pro-C 2", 2, 2),
            "Pro-C 2"
        );
        assert_eq!(
            catalog_name("Saturn", "FabFilter Saturn", 1, 2),
            "Saturn Mono/Stereo"
        );
        assert_eq!(
            catalog_name("Timeless 2", "FabFilter Timeless 2 (SC)", 4, 2),
            "Timeless 2 (Side chain)"
        );
        assert_eq!(catalog_name("", "ValhallaRoom_x64", 2, 2), "ValhallaRoom");
        assert_eq!(catalog_name("CLA-76 Mono", "x", 1, 1), "CLA-76 Mono");
    }

    #[test]
    fn class_ids_are_stable_and_tagged() {
        let cid = class_id(i32::from_be_bytes(*b"FQ3p"));
        let bytes: Vec<u8> = cid.iter().map(|&c| c as u8).collect();
        assert_eq!(&bytes[..8], b"VST2FQ3p");
        assert_eq!(&bytes[8..], &[0; 8]);
    }

    #[test]
    fn categories_keep_effects_and_drop_instruments() {
        assert_eq!(sub_categories(CATEGORY_SYNTH, 0), "Instrument|Synth");
        assert_eq!(sub_categories(CATEGORY_SYNTH, 2), "Fx");
        assert_eq!(sub_categories(6, 2), "Fx|Reverb");
    }

    #[test]
    fn effect_layout_matches_the_abi() {
        // 64-bit: pointers and isize are 8 bytes; `future` ends the struct.
        assert_eq!(std::mem::offset_of!(AEffect, num_params), 44);
        assert_eq!(std::mem::offset_of!(AEffect, host_data), 64);
        assert_eq!(std::mem::offset_of!(AEffect, unique_id), 112);
        assert_eq!(std::mem::offset_of!(AEffect, process_replacing), 120);
        assert_eq!(std::mem::size_of::<ParameterProperties>(), 152);
        assert_eq!(std::mem::size_of::<ERect>(), 8);
    }
}
