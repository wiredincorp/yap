//! M4 processing proof in a disposable process, separate from the live engine.
//! This is a float32 synthetic-audio probe (stereo signal, mono or stereo
//! buses), not live chain hosting.
use serde::Serialize;
use std::{ffi::c_void, path::Path, ptr};
use vst3::{
    Class, ComPtr, ComWrapper, Interface,
    Steinberg::{Vst::*, *},
};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW},
        },
    },
    core::{HSTRING, s},
};

const RATE: f64 = 48_000.0;
const BLOCK: usize = 128;
const BLOCKS: usize = 128;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeParameter {
    id: u32,
    normalized_value: f64,
}
impl ProbeParameter {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (id, value) = text.split_once('=').ok_or("--param requires ID=VALUE")?;
        let id = id
            .parse()
            .map_err(|_| "Parameter ID must be an unsigned integer")?;
        let normalized_value: f64 = value
            .parse()
            .map_err(|_| "Parameter value must be a number from 0 to 1")?;
        if !normalized_value.is_finite() || !(0.0..=1.0).contains(&normalized_value) {
            return Err("Parameter value must be finite and between 0 and 1".into());
        }
        Ok(Self {
            id,
            normalized_value,
        })
    }
}

struct ParameterPoint(ProbeParameter);
impl Class for ParameterPoint {
    type Interfaces = (IParamValueQueue,);
}
impl IParamValueQueueTrait for ParameterPoint {
    unsafe fn getParameterId(&self) -> ParamID {
        self.0.id
    }
    unsafe fn getPointCount(&self) -> i32 {
        1
    }
    unsafe fn getPoint(&self, index: i32, offset: *mut i32, value: *mut f64) -> tresult {
        if index != 0 || offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: SDK caller provides two writable result pointers.
        unsafe {
            *offset = 0;
            *value = self.0.normalized_value;
        }
        kResultOk
    }
    unsafe fn addPoint(&self, _offset: i32, _value: f64, index: *mut i32) -> tresult {
        if !index.is_null() {
            unsafe {
                *index = -1;
            }
        }
        kNotImplemented
    }
}
struct ParameterChanges {
    point: ComPtr<IParamValueQueue>,
}
impl Class for ParameterChanges {
    type Interfaces = (IParameterChanges,);
}
impl IParameterChangesTrait for ParameterChanges {
    unsafe fn getParameterCount(&self) -> i32 {
        1
    }
    unsafe fn getParameterData(&self, index: i32) -> *mut IParamValueQueue {
        // SDK returns a borrowed queue valid for this process call. No AddRef
        // or allocation is needed when the plugin reads the fixed point.
        if index == 0 {
            self.point.as_ptr()
        } else {
            ptr::null_mut()
        }
    }
    unsafe fn addParameterData(
        &self,
        _id: *const ParamID,
        index: *mut i32,
    ) -> *mut IParamValueQueue {
        if !index.is_null() {
            unsafe {
                *index = -1;
            }
        }
        ptr::null_mut()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub path: String,
    pub name: String,
    pub class_id: String,
    pub sample_rate: f64,
    pub block_frames: usize,
    pub processed_frames: usize,
    pub latency_samples: u32,
    pub input_buses: i32,
    pub output_buses: i32,
    pub exact_arrangement_accepted: bool,
    /// How the main buses are wired to yap's stereo signal.
    pub layout: MainLayout,
    pub processing_transition_implemented: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameter: Option<ProbeParameter>,
    pub output_peak: f64,
    pub input_rms: f64,
    pub output_rms: f64,
    pub max_difference_from_input: f64,
    pub non_silent: bool,
    pub status: &'static str,
}

pub(crate) struct Apartment;
impl Apartment {
    pub(crate) fn enter() -> Result<Self, String> {
        // SAFETY: this CLI mode owns its main thread for the full probe.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| e.to_string())?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub(crate) struct Module {
    handle: HMODULE,
    pub(crate) factory: Option<ComPtr<IPluginFactory>>,
    initialized: bool,
}
impl Module {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        let binary = crate::plugins::binary(path)?;
        // SAFETY: the user-selected module is loaded only in this disposable
        // child. Canonical absolute path is required by this search mode.
        unsafe {
            let handle = LoadLibraryExW(
                &HSTRING::from(binary.as_os_str()),
                None,
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
            .map_err(|e| e.to_string())?;
            let mut module = Self {
                handle,
                factory: None,
                initialized: false,
            };
            if let Some(init) = GetProcAddress(handle, s!("InitDll")) {
                let init: unsafe extern "system" fn() -> bool = std::mem::transmute(init);
                if !init() {
                    return Err("VST3 InitDll failed".into());
                }
                module.initialized = true;
            }
            match GetProcAddress(handle, s!("GetPluginFactory")) {
                Some(get_factory) => {
                    let get_factory: unsafe extern "system" fn() -> *mut IPluginFactory =
                        std::mem::transmute(get_factory);
                    module.factory = Some(
                        ComPtr::from_raw(get_factory()).ok_or("GetPluginFactory returned null")?,
                    );
                }
                // A VST2 module: its one effect is presented as a VST3 factory.
                None => {
                    let entry = GetProcAddress(handle, s!("VSTPluginMain"))
                        .or_else(|| GetProcAddress(handle, s!("main")))
                        .ok_or("No VST entry point: this file is not a VST plugin")?;
                    let entry: crate::vst2::MainProc = std::mem::transmute(entry);
                    module.factory = Some(crate::vst2::factory(entry, &binary)?);
                }
            }
            Ok(module)
        }
    }
}
impl Drop for Module {
    fn drop(&mut self) {
        // Release all factory references before unloading its implementation.
        drop(self.factory.take());
        // SAFETY: this owns the LoadLibrary handle and optional successful InitDll.
        unsafe {
            if self.initialized
                && let Some(exit) = GetProcAddress(self.handle, s!("ExitDll"))
            {
                let exit: unsafe extern "system" fn() -> bool = std::mem::transmute(exit);
                exit();
            }
            let _ = FreeLibrary(self.handle);
        }
    }
}

struct Host;
impl Class for Host {
    type Interfaces = (IHostApplication,);
}
impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: SDK provides writable fixed-size String128 storage.
        unsafe {
            *name = [0; 128];
            for (to, from) in (*name)
                .iter_mut()
                .zip("yap processing probe".encode_utf16())
            {
                *to = from;
            }
        }
        kResultOk
    }
    unsafe fn createInstance(
        &self,
        _cid: *mut TUID,
        _iid: *mut TUID,
        object: *mut *mut c_void,
    ) -> tresult {
        if !object.is_null() {
            unsafe {
                *object = ptr::null_mut();
            }
        }
        kNoInterface
    }
}

struct Component {
    component: ComPtr<IComponent>,
    processor: Option<ComPtr<IAudioProcessor>>,
    _host: ComPtr<FUnknown>,
    initialized: bool,
    active: bool,
    processing: bool,
}
impl Component {
    fn finish(&mut self) -> Result<(), String> {
        let mut failure = None;
        let mut record = |result: Result<(), String>| {
            if let Err(error) = result {
                failure.get_or_insert(error);
            }
        };
        // Attempt every cleanup stage even if a plugin rejects an earlier one.
        // SAFETY: interfaces and their implementing module stay owned and alive.
        unsafe {
            if self.processing {
                self.processing = false;
                record(
                    check_processing(
                        self.processor.as_ref().unwrap().setProcessing(0),
                        "setProcessing(false)",
                    )
                    .map(|_| ()),
                );
            }
            if self.active {
                self.active = false;
                record(check(self.component.setActive(0), "setActive(false)"));
            }
            if self.initialized {
                self.initialized = false;
                record(check(self.component.terminate(), "terminate"));
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
impl Drop for Component {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

pub(crate) fn check(result: tresult, stage: &str) -> Result<(), String> {
    if result == kResultOk {
        Ok(())
    } else {
        Err(format!("VST3 {stage} failed ({result})"))
    }
}
pub(crate) fn check_processing(result: tresult, stage: &str) -> Result<bool, String> {
    // Steinberg AudioEffect's default implementation returns kNotImplemented.
    // Send the notification, tolerate that default, and still require process
    // itself to succeed. Other failures are never treated as successful audio.
    if result == kNotImplemented {
        Ok(false)
    } else {
        check(result, stage).map(|()| true)
    }
}
/// A class ID as 32 upper-case hex digits, in the byte order the factory reports.
pub(crate) fn class_hex(cid: &TUID) -> String {
    cid.iter().map(|c| format!("{:02X}", *c as u8)).collect()
}

pub(crate) fn text(bytes: &[i8]) -> String {
    let bytes: Vec<u8> = bytes
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// SDK process arrays include inactive buses at their original indices. Their
/// channel-pointer arrays must exist and match the negotiated arrangements;
/// only the sample pointers of inactive channels may be null.
pub(crate) struct BusBuffers {
    _channel_pointers: Vec<Box<[*mut f32]>>,
    pub(crate) descriptors: Vec<AudioBusBuffers>,
}
impl BusBuffers {
    pub(crate) fn new(channel_counts: &[i32], main: [*mut f32; 2]) -> Result<Self, String> {
        if !matches!(channel_counts.first(), Some(1 | 2))
            || channel_counts.iter().any(|count| !(1..=64).contains(count))
        {
            return Err("Invalid negotiated audio bus channel count".into());
        }
        let mut channel_pointers: Vec<Box<[*mut f32]>> = channel_counts
            .iter()
            .enumerate()
            .map(|(index, count)| {
                if index == 0 {
                    main[..*count as usize].to_vec().into_boxed_slice()
                } else {
                    vec![ptr::null_mut(); *count as usize].into_boxed_slice()
                }
            })
            .collect();
        let descriptors = channel_pointers
            .iter_mut()
            .map(|channels| AudioBusBuffers {
                numChannels: channels.len() as i32,
                silenceFlags: 0,
                __field0: AudioBusBuffers__type0 {
                    channelBuffers32: channels.as_mut_ptr(),
                },
            })
            .collect();
        Ok(Self {
            _channel_pointers: channel_pointers,
            descriptors,
        })
    }
}

/// How a plugin's main buses carry yap's stereo signal. A mono input gets
/// the average of both sides (the same signal twice when a single capture
/// channel is used, so its level is kept); a mono output goes to both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MainLayout {
    pub inputs: u8,
    pub outputs: u8,
}

impl MainLayout {
    pub const STEREO: Self = Self {
        inputs: 2,
        outputs: 2,
    };

    /// Arrangements asked for, best first. A plugin that accepts none of them
    /// may still adapt to one, which is checked afterwards.
    const CANDIDATES: [(SpeakerArrangement, SpeakerArrangement); 4] = [
        (SpeakerArr::kStereo, SpeakerArr::kStereo),
        (SpeakerArr::kMono, SpeakerArr::kStereo),
        (SpeakerArr::kMono, SpeakerArr::kMono),
        (SpeakerArr::kStereo, SpeakerArr::kMono),
    ];

    fn from_arrangements(input: SpeakerArrangement, output: SpeakerArrangement) -> Option<Self> {
        let channels = |arrangement| match arrangement {
            SpeakerArr::kMono => Some(1),
            SpeakerArr::kStereo => Some(2),
            _ => None,
        };
        Some(Self {
            inputs: channels(input)?,
            outputs: channels(output)?,
        })
    }

    /// Fills the plugin's planar input from `frames` of interleaved stereo.
    pub fn split(self, stereo: &[f32], left: &mut [f32], right: &mut [f32]) {
        let frames = stereo.as_chunks::<2>().0.iter().zip(left.iter_mut());
        if self.inputs == 1 {
            for (frame, mono) in frames {
                *mono = 0.5 * (frame[0] + frame[1]);
            }
        } else {
            for ((frame, left), right) in frames.zip(right.iter_mut()) {
                *left = frame[0];
                *right = frame[1];
            }
        }
    }

    /// Writes the plugin's planar output back as interleaved stereo.
    /// `silence` is the main bus's silence flags.
    pub fn merge(self, left: &[f32], right: &[f32], silence: u64, stereo: &mut [f32]) {
        let right = if self.outputs == 1 { left } else { right };
        let left_silent = silence & 1 != 0;
        let right_silent = silence & if self.outputs == 1 { 1 } else { 2 } != 0;
        let pairs = stereo.as_chunks_mut::<2>().0;
        match (left_silent, right_silent) {
            (true, true) => {
                let frames = pairs.len().min(left.len()).min(right.len());
                stereo[..frames * 2].fill(0.0);
            }
            (false, false) => {
                for ((frame, &l), &r) in pairs.iter_mut().zip(left).zip(right) {
                    frame[0] = l;
                    frame[1] = r;
                }
            }
            (true, false) => {
                for (frame, &r) in pairs.iter_mut().zip(right) {
                    frame[0] = 0.0;
                    frame[1] = r;
                }
            }
            (false, true) => {
                for (frame, &l) in pairs.iter_mut().zip(left) {
                    frame[0] = l;
                    frame[1] = 0.0;
                }
            }
        }
    }

    /// How the plugin is wired, for reports.
    pub fn describe(self) -> &'static str {
        match (self.inputs, self.outputs) {
            (1, 1) => "mono",
            (1, _) => "mono in, stereo out",
            (_, 1) => "stereo in, mono out",
            _ => "stereo",
        }
    }
}

/// Agrees the main buses with a plugin and activates them: stereo if it
/// takes stereo, else mono on either side. Extra buses (side chains) stay
/// inactive. Returns the layout, each direction's channel counts and whether
/// the plugin took the first arrangement asked for as it was.
///
/// # Safety
/// `component` and `processor` must be live interfaces of one initialized,
/// inactive plugin, used on the thread that owns them.
pub(crate) unsafe fn negotiate_buses(
    component: &ComPtr<IComponent>,
    processor: &ComPtr<IAudioProcessor>,
) -> Result<(MainLayout, [Vec<i32>; 2], bool), String> {
    // SAFETY: (whole body) SDK calls on live interfaces, per the contract.
    unsafe {
        let current = |direction| -> Result<Vec<SpeakerArrangement>, String> {
            let count = component.getBusCount(MediaTypes_::kAudio, direction);
            if !(1..=128).contains(&count) {
                return Err(
                    "yap hosts audio effects with a main input and output; this plugin has none"
                        .into(),
                );
            }
            (0..count)
                .map(|index| {
                    let mut arrangement = 0;
                    check(
                        processor.getBusArrangement(direction, index, &mut arrangement),
                        "getBusArrangement",
                    )
                    .map(|()| arrangement)
                })
                .collect()
        };
        let main = |direction| {
            let mut actual = 0;
            check(
                processor.getBusArrangement(direction, 0, &mut actual),
                "main bus arrangement",
            )
            .map(|()| actual)
        };
        let original = [
            current(BusDirections_::kInput)?,
            current(BusDirections_::kOutput)?,
        ];
        let mut agreed = None;
        for (index, (input, output)) in MainLayout::CANDIDATES.into_iter().enumerate() {
            let [mut inputs, mut outputs] = original.clone();
            inputs[0] = input;
            outputs[0] = output;
            let result = processor.setBusArrangements(
                inputs.as_mut_ptr(),
                inputs.len() as i32,
                outputs.as_mut_ptr(),
                outputs.len() as i32,
            );
            // kResultFalse may mean an adapted arrangement, so the actual main
            // buses decide rather than the result.
            if result != kResultOk && result != kResultFalse {
                continue;
            }
            let actual = (
                main(BusDirections_::kInput)?,
                main(BusDirections_::kOutput)?,
            );
            if let Some(layout) = MainLayout::from_arrangements(actual.0, actual.1) {
                agreed = Some((layout, index == 0 && result == kResultOk));
                break;
            }
        }
        let Some((layout, exact)) = agreed else {
            return Err(
                "yap hosts effects whose main input and output are mono or stereo; this plugin offers neither"
                    .into(),
            );
        };
        let mut channel_counts = [Vec::new(), Vec::new()];
        for (direction, main_channels) in [
            (BusDirections_::kInput, layout.inputs),
            (BusDirections_::kOutput, layout.outputs),
        ] {
            let count = component.getBusCount(MediaTypes_::kAudio, direction);
            for index in 0..count {
                let mut bus: BusInfo = std::mem::zeroed();
                check(
                    component.getBusInfo(MediaTypes_::kAudio, direction, index, &mut bus),
                    "getBusInfo",
                )?;
                if index == 0
                    && (bus.channelCount != i32::from(main_channels)
                        || bus.busType != BusTypes_::kMain)
                {
                    return Err("The plugin's first bus is not its main bus".into());
                }
                channel_counts[direction as usize].push(bus.channelCount);
                check(
                    component.activateBus(
                        MediaTypes_::kAudio,
                        direction,
                        index,
                        u8::from(index == 0),
                    ),
                    "activateBus",
                )?;
            }
        }
        Ok((layout, channel_counts, exact))
    }
}

/// Call from --probe-vst3 only. A parent must impose a wall-time deadline.
/// No microphone is captured, no output endpoint is opened and no audio is sent.
pub fn probe(
    path: &Path,
    parameter: Option<ProbeParameter>,
    class_id: Option<&str>,
) -> Result<ProbeReport, String> {
    let _apartment = Apartment::enter()?;
    let module = Module::load(path)?;
    let factory = module.factory.as_ref().unwrap();
    // SAFETY: these are SDK-generated interface layouts. The factory/module is
    // kept alive until after component termination and COM reference release.
    // The process boundary contains crashes; it is not an OS security sandbox.
    unsafe {
        let count = factory.countClasses();
        if !(0..=1024).contains(&count) {
            return Err("Invalid VST3 class count".into());
        }
        let mut selected = None;
        for index in 0..count {
            let mut class: PClassInfo = std::mem::zeroed();
            if factory.getClassInfo(index, &mut class) == kResultOk
                && text(&class.category) == "Audio Module Class"
                && class_id.is_none_or(|wanted| class_hex(&class.cid).eq_ignore_ascii_case(wanted))
            {
                selected = Some(class);
                break;
            }
        }
        let class = selected.ok_or("No VST3 audio component class")?;
        let mut object = ptr::null_mut();
        check(
            factory.createInstance(
                class.cid.as_ptr().cast(),
                IComponent::IID.as_ptr().cast(),
                &mut object,
            ),
            "createInstance(IComponent)",
        )?;
        let component = ComPtr::from_raw(object.cast::<IComponent>()).ok_or("Null IComponent")?;
        let host = ComWrapper::new(Host).to_com_ptr::<FUnknown>().unwrap();
        let mut instance = Component {
            component,
            processor: None,
            _host: host,
            initialized: false,
            active: false,
            processing: false,
        };
        check(
            instance.component.initialize(instance._host.as_ptr()),
            "initialize",
        )?;
        instance.initialized = true;
        let processor = instance
            .component
            .cast::<IAudioProcessor>()
            .ok_or("No IAudioProcessor interface")?;
        instance.processor = Some(processor);
        let processor = instance.processor.as_ref().unwrap();
        check(
            processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32),
            "float32 support",
        )?;
        let (layout, channel_counts, exact_arrangement_accepted) =
            negotiate_buses(&instance.component, processor)?;
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32,
            maxSamplesPerBlock: BLOCK as i32,
            sampleRate: RATE,
        };
        check(processor.setupProcessing(&mut setup), "setupProcessing")?;
        check(instance.component.setActive(1), "setActive(true)")?;
        instance.active = true;
        let latency = processor.getLatencySamples();
        let processing_transition_implemented =
            check_processing(processor.setProcessing(1), "setProcessing(true)")?;
        instance.processing = true;
        let parameter_changes = parameter.map(|parameter| {
            let point = ComWrapper::new(ParameterPoint(parameter))
                .to_com_ptr::<IParamValueQueue>()
                .unwrap();
            ComWrapper::new(ParameterChanges { point })
                .to_com_ptr::<IParameterChanges>()
                .unwrap()
        });

        // Planar sample/pointer arrays are allocated before any process call.
        let mut input = [[0.0f32; BLOCK]; 2];
        let mut output = [[0.0f32; BLOCK]; 2];
        let mut input_buses = BusBuffers::new(
            &channel_counts[0],
            [input[0].as_mut_ptr(), input[1].as_mut_ptr()],
        )?;
        let mut output_buses = BusBuffers::new(
            &channel_counts[1],
            [output[0].as_mut_ptr(), output[1].as_mut_ptr()],
        )?;
        let mut context: ProcessContext = std::mem::zeroed();
        context.sampleRate = RATE;
        context.tempo = 120.0;
        context.timeSigNumerator = 4;
        context.timeSigDenominator = 4;
        context.state = (ProcessContext_::StatesAndFlags_::kPlaying
            | ProcessContext_::StatesAndFlags_::kTempoValid
            | ProcessContext_::StatesAndFlags_::kTimeSigValid) as u32;
        let (mut input_energy, mut output_energy, mut peak, mut difference) =
            (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for block in 0..BLOCKS {
            let [left, right] = &mut input;
            for (frame, (left, right)) in left.iter_mut().zip(right).enumerate() {
                let sample = (0.1
                    * (std::f64::consts::TAU * 997.0 * ((block * BLOCK + frame) as f64) / RATE)
                        .sin()) as f32;
                *left = sample;
                *right = sample;
            }
            output[0].fill(f32::NAN);
            output[1].fill(f32::NAN);
            let original = input;
            output_buses.descriptors[0].silenceFlags = 0;
            context.projectTimeSamples = (block * BLOCK) as i64;
            context.continousTimeSamples = context.projectTimeSamples;
            context.projectTimeMusic = (block * BLOCK) as f64 / RATE * 2.0;
            let mut data = ProcessData {
                processMode: setup.processMode,
                symbolicSampleSize: setup.symbolicSampleSize,
                numSamples: BLOCK as i32,
                numInputs: input_buses.descriptors.len() as i32,
                numOutputs: output_buses.descriptors.len() as i32,
                inputs: input_buses.descriptors.as_mut_ptr(),
                outputs: output_buses.descriptors.as_mut_ptr(),
                inputParameterChanges: if block == 0 {
                    parameter_changes
                        .as_ref()
                        .map_or(ptr::null_mut(), |p| p.as_ptr())
                } else {
                    ptr::null_mut()
                },
                outputParameterChanges: ptr::null_mut(),
                inputEvents: ptr::null_mut(),
                outputEvents: ptr::null_mut(),
                processContext: &mut context,
            };
            check(processor.process(&mut data), "process")?;
            for (channel, original) in original.iter().enumerate() {
                // A mono output plays on both sides.
                let source_channel = channel.min(usize::from(layout.outputs) - 1);
                let silent = output_buses.descriptors[0].silenceFlags & (1 << source_channel) != 0;
                for frame in 0..BLOCK {
                    let sample = if silent {
                        0.0
                    } else {
                        f64::from(output[source_channel][frame])
                    };
                    if !sample.is_finite() {
                        return Err("Plugin left non-finite/unwritten output samples".into());
                    }
                    let source = f64::from(original[frame]);
                    input_energy += source * source;
                    output_energy += sample * sample;
                    peak = peak.max(sample.abs());
                    difference = difference.max((sample - source).abs());
                }
            }
        }
        instance.finish()?;
        let samples = (BLOCK * BLOCKS * 2) as f64;
        Ok(ProbeReport {
            path: path.display().to_string(),
            name: text(&class.name),
            class_id: class_hex(&class.cid),

            sample_rate: RATE,
            block_frames: BLOCK,
            processed_frames: BLOCK * BLOCKS,
            latency_samples: latency,
            input_buses: input_buses.descriptors.len() as i32,
            output_buses: output_buses.descriptors.len() as i32,
            exact_arrangement_accepted,
            layout,
            processing_transition_implemented,
            parameter,
            output_peak: peak,
            input_rms: (input_energy / samples).sqrt(),
            output_rms: (output_energy / samples).sqrt(),
            max_difference_from_input: difference,
            non_silent: output_energy > 1e-15,
            status: "synthetic processing probe completed",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn process_descriptors_preserve_inactive_bus_indices_and_channel_arrays() {
        let mut samples = [[0.0f32; BLOCK]; 2];
        let main = [samples[0].as_mut_ptr(), samples[1].as_mut_ptr()];
        let buses = BusBuffers::new(&[2, 1, 4], main).unwrap();
        assert_eq!(buses.descriptors.len(), 3);
        for (index, expected_channels) in [2, 1, 4].into_iter().enumerate() {
            let descriptor = &buses.descriptors[index];
            assert_eq!(descriptor.numChannels, expected_channels);
            // SAFETY: BusBuffers owns the channel-pointer arrays. Main sample
            // arrays stay alive here; inactive sample pointers may be null.
            unsafe {
                let pointers = descriptor.__field0.channelBuffers32;
                assert!(!pointers.is_null());
                let channels = std::slice::from_raw_parts(pointers, expected_channels as usize);
                if index == 0 {
                    assert_eq!(channels, &main);
                } else {
                    assert!(channels.iter().all(|pointer| pointer.is_null()));
                }
            }
        }
        // A mono main bus is taken; it uses the first sample array only.
        assert!(BusBuffers::new(&[1], main).is_ok());
        assert!(BusBuffers::new(&[3], main).is_err());
        assert!(BusBuffers::new(&[2, 65], main).is_err());
    }

    #[test]
    fn sdk_default_processing_notification_is_tolerated_but_real_errors_are_not() {
        assert!(check_processing(kResultOk, "setProcessing").unwrap());
        assert!(!check_processing(kNotImplemented, "setProcessing").unwrap());
        assert!(check_processing(kResultFalse, "setProcessing").is_err());
        assert!(check_processing(kInternalError, "setProcessing").is_err());
    }

    #[test]
    fn parameter_inputs_reject_invalid_ids_nonfinite_values_and_out_of_range_values() {
        for bad in ["0=NaN", "0=inf", "0=-0.1", "0=1.1", "-1=0.5", "1", "0=1=2"] {
            assert!(ProbeParameter::parse(bad).is_err(), "accepted {bad}");
        }
        let parameter = ProbeParameter::parse("0=0.25").unwrap();
        assert_eq!(parameter.id, 0);
        assert_eq!(parameter.normalized_value, 0.25);
    }

    #[test]
    fn parameter_queue_exposes_one_borrowed_point_and_rejects_bad_offsets() {
        let point = ComWrapper::new(ParameterPoint(ProbeParameter {
            id: 7,
            normalized_value: 0.25,
        }))
        .to_com_ptr::<IParamValueQueue>()
        .unwrap();
        let changes = ComWrapper::new(ParameterChanges { point })
            .to_com_ptr::<IParameterChanges>()
            .unwrap();
        // SAFETY: valid COM objects and stack output pointers; interfaces stay
        // alive throughout these calls, including the borrowed queue reference.
        unsafe {
            assert_eq!(changes.getParameterCount(), 1);
            assert!(changes.getParameterData(1).is_null());
            let point = vst3::ComRef::from_raw(changes.getParameterData(0)).unwrap();
            assert_eq!(point.getParameterId(), 7);
            assert_eq!(point.getPointCount(), 1);
            let (mut offset, mut value) = (-1, 0.0);
            assert_eq!(point.getPoint(0, &mut offset, &mut value), kResultOk);
            assert_eq!((offset, value), (0, 0.25));
            assert_eq!(point.getPoint(1, &mut offset, &mut value), kInvalidArgument);
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn a_mono_input_gets_the_average_of_both_sides() {
        let stereo = [0.5, 0.5, 1.0, 0.0, -0.25, 0.25];
        let (mut left, mut right) = ([9.0f32; 3], [9.0f32; 3]);
        MainLayout {
            inputs: 1,
            outputs: 2,
        }
        .split(&stereo, &mut left, &mut right);
        assert_eq!(left, [0.5, 0.5, 0.0]);
        assert_eq!(right, [9.0; 3], "the unused side is left alone");
        MainLayout::STEREO.split(&stereo, &mut left, &mut right);
        assert_eq!((left, right), ([0.5, 1.0, -0.25], [0.5, 0.0, 0.25]));
    }

    #[test]
    fn a_mono_output_plays_on_both_sides() {
        let mut stereo = [0.0f32; 4];
        let mono = MainLayout {
            inputs: 1,
            outputs: 1,
        };
        mono.merge(&[0.3, -0.6], &[7.0, 7.0], 0, &mut stereo);
        assert_eq!(stereo, [0.3, 0.3, -0.6, -0.6]);
        mono.merge(&[0.3, -0.6], &[7.0, 7.0], 1, &mut stereo);
        assert_eq!(stereo, [0.0; 4], "a silent mono bus silences both sides");
        MainLayout::STEREO.merge(&[0.1, 0.2], &[0.3, 0.4], 2, &mut stereo);
        assert_eq!(stereo, [0.1, 0.0, 0.2, 0.0]);
    }

    #[test]
    fn only_mono_and_stereo_main_buses_are_taken() {
        use SpeakerArr::*;
        assert_eq!(
            MainLayout::from_arrangements(kMono, kStereo),
            Some(MainLayout {
                inputs: 1,
                outputs: 2
            })
        );
        assert_eq!(MainLayout::from_arrangements(kStereo, k51), None);
        assert_eq!(
            MainLayout {
                inputs: 1,
                outputs: 2
            }
            .describe(),
            "mono in, stereo out"
        );
        assert_eq!(
            MainLayout {
                inputs: 2,
                outputs: 1
            }
            .describe(),
            "stereo in, mono out"
        );
    }

    #[test]
    fn bus_buffers_take_a_mono_main_bus() {
        let mut one = [0.0f32; 4];
        let mut two = [0.0f32; 4];
        let mono = BusBuffers::new(&[1, 2], [one.as_mut_ptr(), two.as_mut_ptr()]).unwrap();
        assert_eq!(mono.descriptors[0].numChannels, 1);
        assert_eq!(mono.descriptors[1].numChannels, 2);
        assert!(BusBuffers::new(&[3], [one.as_mut_ptr(), two.as_mut_ptr()]).is_err());
    }
}
