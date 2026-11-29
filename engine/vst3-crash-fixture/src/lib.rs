//! A test-only VST3 effect that crashes when asked to. It is a stereo gain
//! (like the vst3-rs gain example) with a second parameter that picks a crash:
//!
//! | `Crash` (normalized) | What happens                                          |
//! |----------------------|-------------------------------------------------------|
//! | 0 (default)          | Nothing: a plain gain, so it passes yap's safety check |
//! | 1/3                  | Access violation inside `process` (audio thread)      |
//! | 2/3                  | `abort` inside `process` (cannot be caught in-process)|
//! | 1                    | `abort` inside the controller's `setParamNormalized`  |
//!
//! yap's tests use it to prove that only the crashing instance is quarantined
//! while the rest of the chain keeps processing. Never ship or install it.
//! A child test process can also opt into an editor that aborts on a posted
//! message to its own child window, after the host's attach call returns.

#![allow(non_snake_case, unsafe_op_in_unsafe_fn, clippy::missing_safety_doc)]

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComRef, ComWrapper, uid};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, PostMessageW, RegisterClassW, WINDOW_EX_STYLE,
    WM_APP, WNDCLASSW, WS_CHILD,
};
use windows::core::w;

const NAME: &str = "yap crash fixture";

const GAIN: u32 = 0;
const CRASH: u32 = 1;

/// Crash modes, from the `Crash` parameter's normalized value.
const NONE: u32 = 0;
const ACCESS_VIOLATION: u32 = 1;
const ABORT_IN_PROCESS: u32 = 2;
const ABORT_IN_CONTROLLER: u32 = 3;

fn mode(value: f64) -> u32 {
    (value.clamp(0.0, 1.0) * 3.0).round() as u32
}

fn copy_cstring(src: &str, dst: &mut [c_char]) {
    let text = CString::new(src).unwrap_or_default();
    for (from, to) in text.as_bytes_with_nul().iter().zip(dst.iter_mut()) {
        *to = *from as c_char;
    }
    if let Some(last) = dst.last_mut() {
        *last = 0;
    }
}

fn copy_wstring(src: &str, dst: &mut [TChar]) {
    let mut len = 0;
    for (from, to) in src.encode_utf16().zip(dst.iter_mut()) {
        *to = from as TChar;
        len += 1;
    }
    if len < dst.len() {
        dst[len] = 0;
    } else if let Some(last) = dst.last_mut() {
        *last = 0;
    }
}

fn crash(mode: u32) {
    match mode {
        ACCESS_VIOLATION => {
            // An address no process maps: the store faults.
            // SAFETY: deliberately invalid; this fixture exists to crash.
            unsafe { ptr::write_volatile(ptr::without_provenance_mut::<u32>(16), 1) };
        }
        ABORT_IN_PROCESS | ABORT_IN_CONTROLLER => std::process::abort(),
        _ => {}
    }
}

struct Processor {
    gain: AtomicU64,
    crash: AtomicU32,
}

impl Class for Processor {
    type Interfaces = (IComponent, IAudioProcessor);
}

impl Processor {
    const CID: TUID = uid(0x79617043, 0x72617368, 0x46697874, 0x75726550);
}

impl IPluginBaseTrait for Processor {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IComponentTrait for Processor {
    unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
        *class_id = Controller::CID;
        kResultOk
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }

    unsafe fn getBusCount(&self, media_type: MediaType, _dir: BusDirection) -> i32 {
        i32::from(media_type == MediaTypes_::kAudio as MediaType)
    }

    unsafe fn getBusInfo(
        &self,
        media_type: MediaType,
        dir: BusDirection,
        index: i32,
        bus: *mut BusInfo,
    ) -> tresult {
        if media_type != MediaTypes_::kAudio as MediaType || index != 0 {
            return kInvalidArgument;
        }
        let bus = &mut *bus;
        bus.mediaType = media_type;
        bus.direction = dir;
        bus.channelCount = 2;
        copy_wstring(
            if dir == BusDirections_::kInput as BusDirection {
                "Input"
            } else {
                "Output"
            },
            &mut bus.name,
        );
        bus.busType = BusTypes_::kMain as BusType;
        bus.flags = BusInfo_::BusFlags_::kDefaultActive as u32;
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _in: *mut RoutingInfo, _out: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        _media_type: MediaType,
        _dir: BusDirection,
        _index: i32,
        _state: TBool,
    ) -> tresult {
        kResultOk
    }

    unsafe fn setActive(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }
}

impl IAudioProcessorTrait for Processor {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        num_ins: i32,
        outputs: *mut SpeakerArrangement,
        num_outs: i32,
    ) -> tresult {
        if num_ins == 1
            && num_outs == 1
            && *inputs == SpeakerArr::kStereo
            && *outputs == SpeakerArr::kStereo
        {
            kResultTrue
        } else {
            kResultFalse
        }
    }

    unsafe fn getBusArrangement(
        &self,
        _dir: BusDirection,
        index: i32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        *arrangement = SpeakerArr::kStereo;
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 {
            kResultOk
        } else {
            kNotImplemented
        }
    }

    unsafe fn getLatencySamples(&self) -> u32 {
        0
    }

    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        kResultOk
    }

    unsafe fn setProcessing(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let data = &*data;
        if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
            for index in 0..changes.getParameterCount() {
                let Some(queue) = ComRef::from_raw(changes.getParameterData(index)) else {
                    continue;
                };
                let (mut offset, mut value) = (0, 0.0);
                if queue.getPoint(queue.getPointCount() - 1, &mut offset, &mut value) != kResultOk {
                    continue;
                }
                match queue.getParameterId() {
                    GAIN => self.gain.store(value.to_bits(), Ordering::Relaxed),
                    CRASH => self.crash.store(mode(value), Ordering::Relaxed),
                    _ => {}
                }
            }
        }
        let mode = self.crash.load(Ordering::Relaxed);
        if mode == ACCESS_VIOLATION || mode == ABORT_IN_PROCESS {
            crash(mode);
        }
        if data.numInputs != 1 || data.numOutputs != 1 || data.numSamples <= 0 {
            return kResultOk;
        }
        let gain = f64::from_bits(self.gain.load(Ordering::Relaxed)) as f32;
        let frames = data.numSamples as usize;
        let input = &*data.inputs;
        let output = &*data.outputs;
        if input.numChannels != 2 || output.numChannels != 2 {
            return kResultOk;
        }
        let inputs = slice::from_raw_parts(input.__field0.channelBuffers32, 2);
        let outputs = slice::from_raw_parts(output.__field0.channelBuffers32, 2);
        for channel in 0..2 {
            let from = slice::from_raw_parts(inputs[channel], frames);
            let to = slice::from_raw_parts_mut(outputs[channel], frames);
            for (to, from) in to.iter_mut().zip(from) {
                *to = from * gain;
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

struct Controller {
    gain: Cell<f64>,
    crash: Cell<f64>,
}

impl Class for Controller {
    type Interfaces = (IEditController,);
}

impl Controller {
    const CID: TUID = uid(0x79617043, 0x72617368, 0x46697874, 0x75726543);
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IEditControllerTrait for Controller {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getParameterCount(&self) -> i32 {
        2
    }

    unsafe fn getParameterInfo(&self, index: i32, info: *mut ParameterInfo) -> tresult {
        let info = &mut *info;
        let (id, title, steps, default) = match index {
            0 => (GAIN, "Gain", 0, 1.0),
            1 => (CRASH, "Crash", 3, 0.0),
            _ => return kInvalidArgument,
        };
        info.id = id;
        copy_wstring(title, &mut info.title);
        copy_wstring(title, &mut info.shortTitle);
        copy_wstring("", &mut info.units);
        info.stepCount = steps;
        info.defaultNormalizedValue = default;
        info.unitId = 0;
        info.flags = ParameterInfo_::ParameterFlags_::kCanAutomate;
        kResultOk
    }

    unsafe fn getParamStringByValue(&self, id: u32, value: f64, string: *mut String128) -> tresult {
        let text = match id {
            GAIN => format!("{value:.3}"),
            CRASH => match mode(value) {
                NONE => "Off".to_owned(),
                ACCESS_VIOLATION => "Access violation in process".to_owned(),
                ABORT_IN_PROCESS => "Abort in process".to_owned(),
                _ => "Abort in controller".to_owned(),
            },
            _ => return kInvalidArgument,
        };
        copy_wstring(&text, &mut *string);
        kResultOk
    }

    unsafe fn getParamValueByString(
        &self,
        _id: u32,
        _string: *mut TChar,
        _value: *mut f64,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _id: u32, value: f64) -> f64 {
        value
    }

    unsafe fn plainParamToNormalized(&self, _id: u32, value: f64) -> f64 {
        value
    }

    unsafe fn getParamNormalized(&self, id: u32) -> f64 {
        match id {
            GAIN => self.gain.get(),
            CRASH => self.crash.get(),
            _ => 0.0,
        }
    }

    unsafe fn setParamNormalized(&self, id: u32, value: f64) -> tresult {
        match id {
            GAIN => self.gain.set(value),
            CRASH => {
                if mode(value) == ABORT_IN_CONTROLLER {
                    crash(ABORT_IN_CONTROLLER);
                }
                self.crash.set(value);
            }
            _ => return kInvalidArgument,
        }
        kResultOk
    }

    unsafe fn setComponentHandler(&self, _handler: *mut IComponentHandler) -> tresult {
        kResultOk
    }

    unsafe fn createView(&self, _name: *const c_char) -> *mut IPlugView {
        if std::env::var_os("YAP_CRASH_FIXTURE_EDITOR").is_none() {
            return ptr::null_mut();
        }
        ComWrapper::new(CrashView(Cell::new(HWND::default())))
            .to_com_ptr::<IPlugView>()
            .map_or(ptr::null_mut(), |view| view.into_raw())
    }
}

struct CrashView(Cell<HWND>);

impl Class for CrashView {
    type Interfaces = (IPlugView,);
}

impl IPlugViewTrait for CrashView {
    unsafe fn isPlatformTypeSupported(&self, platform: FIDString) -> tresult {
        if !platform.is_null() && CStr::from_ptr(platform) == CStr::from_ptr(kPlatformTypeHWND) {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn attached(&self, parent: *mut c_void, platform: FIDString) -> tresult {
        if self.isPlatformTypeSupported(platform) != kResultOk {
            return kInvalidArgument;
        }
        let Ok(module) = GetModuleHandleW(None) else {
            return kResultFalse;
        };
        let class = w!("YapCrashFixtureEditorChild");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(crash_window_proc),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        });
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            class,
            WS_CHILD,
            0,
            0,
            320,
            200,
            Some(HWND(parent)),
            None,
            Some(module.into()),
            None,
        ) else {
            return kResultFalse;
        };
        self.0.set(window);
        if PostMessageW(Some(window), WM_APP, WPARAM(0), LPARAM(0)).is_err() {
            self.removed();
            return kResultFalse;
        }
        kResultOk
    }

    unsafe fn removed(&self) -> tresult {
        let window = self.0.take();
        if !window.is_invalid() {
            let _ = DestroyWindow(window);
        }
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
        *size = ViewRect {
            left: 0,
            top: 0,
            right: 320,
            bottom: 200,
        };
        kResultOk
    }

    unsafe fn onSize(&self, _size: *mut ViewRect) -> tresult {
        kResultOk
    }
    unsafe fn onFocus(&self, _state: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setFrame(&self, _frame: *mut IPlugFrame) -> tresult {
        kResultOk
    }
    unsafe fn canResize(&self) -> tresult {
        kResultFalse
    }
    unsafe fn checkSizeConstraint(&self, _rect: *mut ViewRect) -> tresult {
        kResultFalse
    }
}

unsafe extern "system" fn crash_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_APP {
        std::process::abort();
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory,);
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        let info = &mut *info;
        copy_cstring("yap tests", &mut info.vendor);
        copy_cstring("", &mut info.url);
        copy_cstring("", &mut info.email);
        info.flags = PFactoryInfo_::FactoryFlags_::kUnicode as int32;
        kResultOk
    }

    unsafe fn countClasses(&self) -> i32 {
        2
    }

    unsafe fn getClassInfo(&self, index: i32, info: *mut PClassInfo) -> tresult {
        let info = &mut *info;
        let (cid, category) = match index {
            0 => (Processor::CID, "Audio Module Class"),
            1 => (Controller::CID, "Component Controller Class"),
            _ => return kInvalidArgument,
        };
        info.cid = cid;
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstring(category, &mut info.category);
        copy_cstring(NAME, &mut info.name);
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        object: *mut *mut c_void,
    ) -> tresult {
        let instance = match *(cid as *const TUID) {
            Processor::CID => ComWrapper::new(Processor {
                gain: AtomicU64::new(1.0f64.to_bits()),
                crash: AtomicU32::new(NONE),
            })
            .to_com_ptr::<FUnknown>(),
            Controller::CID => ComWrapper::new(Controller {
                gain: Cell::new(1.0),
                crash: Cell::new(0.0),
            })
            .to_com_ptr::<FUnknown>(),
            _ => None,
        };
        match instance {
            Some(instance) => {
                let pointer = instance.as_ptr();
                ((*(*pointer).vtbl).queryInterface)(pointer, iid as *mut TUID, object)
            }
            None => kInvalidArgument,
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn InitDll() -> bool {
    true
}

#[unsafe(no_mangle)]
extern "system" fn ExitDll() -> bool {
    true
}

#[unsafe(no_mangle)]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory)
        .to_com_ptr::<IPluginFactory>()
        .map_or(ptr::null_mut(), |factory| factory.into_raw())
}
