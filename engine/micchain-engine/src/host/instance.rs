//! One hosted VST3 plugin: component, processor and edit controller, their
//! connection, state, and the real-time node handed to the audio thread.
//!
//! Everything here except [`ProcessorNode::process`] runs on the plugin thread.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use micchain_core::chain::{MAX_BLOCK_FRAMES, PluginNode, PluginRef};
use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};

use super::base64;
use super::com::{capture_state, read_string128, state_stream};
use super::crash::{CrashSite, crash_key, guarded_process};
use crate::plugin_probe::{
    BusBuffers, MainLayout, Module, check, check_processing, class_hex, negotiate_buses, text,
};

/// Distinct parameters one process call can carry. Further edits wait for the
/// next block, so nothing is lost.
const MAX_CHANGES_PER_BLOCK: usize = 64;

/// Editor parameter edits that can be in flight to the audio thread.
const PARAMETER_QUEUE: usize = 1024;

/// Parameters reported to clients for the generic controls.
const MAX_LISTED_PARAMETERS: i32 = 4096;

/// A parameter with at most this many steps has each step's name listed, so
/// yap's controls can offer the choices in a dropdown.
const MAX_LISTED_STEPS: i32 = 128;

/// Step names read for one listing across all parameters. A plugin with
/// thousands of list parameters gets names for the first ones; the rest step
/// through their values as before.
const MAX_LISTED_STEP_NAMES: usize = 8192;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParameterInfo {
    pub id: u32,
    pub title: String,
    pub units: String,
    pub step_count: i32,
    pub default_value: f64,
    pub value: f64,
    pub text: String,
    pub read_only: bool,
    pub hidden: bool,
    pub bypass: bool,
    /// Automatable parameters are part of the sound; others are often editor-only.
    pub can_automate: bool,
    /// The plugin marks this a list of named choices (`kIsList`).
    pub is_list: bool,
    /// The name of each step, from 0 to `step_count`, for parameters with 2 to
    /// [`MAX_LISTED_STEPS`] steps whose plugin names every step. Empty otherwise.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// The unit (group) the parameter belongs to, such as "Band 1" or
    /// "Compressor › Sidechain", for plugins that describe units. Empty for
    /// parameters of the root unit.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unit: String,
}

/// Parameter edits on their way from the controller side to the processor.
#[derive(Default)]
struct ParameterLink {
    producer: Option<Producer<(u32, f64)>>,
    /// Edits made while no node exists or the queue was full.
    pending: HashMap<u32, f64>,
}

impl ParameterLink {
    fn send(&mut self, id: u32, value: f64) {
        self.flush();
        let sent = self
            .producer
            .as_mut()
            .is_some_and(|producer| producer.push((id, value)).is_ok());
        if !sent {
            self.pending.insert(id, value);
        }
    }

    fn flush(&mut self) {
        let Some(producer) = &mut self.producer else {
            return;
        };
        let ids: Vec<u32> = self.pending.keys().copied().collect();
        for id in ids {
            if producer.push((id, self.pending[&id])).is_err() {
                break;
            }
            self.pending.remove(&id);
        }
    }
}

/// State the component handler shares with the host.
pub(crate) struct HandlerShared {
    link: RefCell<ParameterLink>,
    /// Edits since the host last reported them to clients.
    pub(crate) edited: RefCell<HashMap<u32, f64>>,
    pub(crate) restart_flags: Cell<i32>,
    dirty: Arc<AtomicBool>,
}

struct ComponentHandler(Rc<HandlerShared>);

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if !value.is_finite() {
            return kInvalidArgument;
        }
        let value = value.clamp(0.0, 1.0);
        self.0.link.borrow_mut().send(id, value);
        self.0.edited.borrow_mut().insert(id, value);
        self.0.dirty.store(true, Ordering::Relaxed);
        kResultOk
    }

    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        self.0.dirty.store(true, Ordering::Relaxed);
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.0.restart_flags.set(self.0.restart_flags.get() | flags);
        self.0.dirty.store(true, Ordering::Relaxed);
        kResultOk
    }
}

pub(crate) struct Instance {
    pub(crate) plugin: PluginRef,
    pub(crate) controller: Option<ComPtr<IEditController>>,
    pub(crate) handler: Rc<HandlerShared>,
    /// The latency the processor reported, in samples. Shared with the
    /// [`LoadedPlugin`](super::LoadedPlugin) so a change the plugin reports
    /// while running reaches the engine without a request.
    pub(crate) latency: Arc<AtomicU32>,
    pub(crate) rate: Option<u32>,
    component: Option<ComPtr<IComponent>>,
    processor: Option<ComPtr<IAudioProcessor>>,
    separate_controller: bool,
    points: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    channel_counts: [Vec<i32>; 2],
    /// How the main buses carry the stereo signal.
    pub(crate) layout: MainLayout,
    /// Component and controller state right after creation, and the writable
    /// parameters it has with them. A reused instance must get back to these.
    defaults: (Option<Vec<u8>>, Option<Vec<u8>>),
    default_values: Vec<(u32, f64)>,
    component_initialized: bool,
    controller_initialized: bool,
    active: bool,
    processing: bool,
    /// Held by every live node, so the host knows when audio stops using it.
    lease: Arc<()>,
    /// Non-zero once a `process` call raised an exception (its code). The
    /// instance is never called again; see [`super::crash`].
    pub(crate) fault: Arc<AtomicU32>,
    crash_site: Arc<CrashSite>,
    _handler_object: Option<ComPtr<IComponentHandler>>,
    _host: ComPtr<FUnknown>,
    // Declared last: the module must outlive every interface above.
    _module: Rc<Module>,
}

impl Instance {
    /// Creates and initializes the plugin, connects its controller, and
    /// restores `plugin.state` / `plugin.controller_state` when present.
    pub(crate) fn create(
        plugin: &PluginRef,
        module: Rc<Module>,
        host: ComPtr<FUnknown>,
        dirty: Arc<AtomicBool>,
        crash_site: Arc<CrashSite>,
    ) -> Result<Self, String> {
        let handler = Rc::new(HandlerShared {
            link: RefCell::default(),
            edited: RefCell::default(),
            restart_flags: Cell::new(0),
            dirty,
        });
        let mut instance = Self {
            plugin: PluginRef {
                state: None,
                controller_state: None,
                ..plugin.clone()
            },
            controller: None,
            handler: Rc::clone(&handler),
            latency: Arc::new(AtomicU32::new(0)),
            rate: None,
            component: None,
            processor: None,
            separate_controller: false,
            points: None,
            channel_counts: [Vec::new(), Vec::new()],
            layout: MainLayout::STEREO,
            defaults: (None, None),
            default_values: Vec::new(),
            component_initialized: false,
            controller_initialized: false,
            active: false,
            processing: false,
            lease: Arc::new(()),
            fault: Arc::new(AtomicU32::new(0)),
            crash_site,
            _handler_object: None,
            _host: host,
            _module: module,
        };
        // On any error below, Drop undoes whatever was set up so far.
        // SAFETY: SDK interface calls on the plugin thread; every pointer comes
        // from the module, which the instance keeps loaded.
        unsafe { instance.set_up(plugin)? };
        Ok(instance)
    }

    unsafe fn set_up(&mut self, plugin: &PluginRef) -> Result<(), String> {
        let module = Rc::clone(&self._module);
        let factory = module.factory.as_ref().ok_or("No plugin factory")?;
        // SAFETY: (whole body) SDK calls on live interfaces; see `create`.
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
                    && class_hex(&class.cid).eq_ignore_ascii_case(&plugin.class_id)
                {
                    selected = Some(class);
                    break;
                }
            }
            let class = selected.ok_or("The plugin class was not found in this module")?;
            let mut object = ptr::null_mut();
            check(
                factory.createInstance(
                    class.cid.as_ptr().cast(),
                    IComponent::IID.as_ptr().cast(),
                    &mut object,
                ),
                "createInstance(IComponent)",
            )?;
            let component =
                ComPtr::from_raw(object.cast::<IComponent>()).ok_or("Null IComponent")?;
            self.component = Some(component.clone());
            check(component.initialize(self._host.as_ptr()), "initialize")?;
            self.component_initialized = true;

            let processor = component
                .cast::<IAudioProcessor>()
                .ok_or("The plugin has no audio processor")?;
            self.processor = Some(processor.clone());
            if processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32) != kResultOk {
                return Err("The plugin cannot process 32-bit float audio".into());
            }
            self.negotiate_buses(&component, &processor)?;

            // A separate edit controller class, or the component itself.
            let mut controller_cid: TUID = [0; 16];
            let separate = component.getControllerClassId(&mut controller_cid) == kResultOk
                && controller_cid.iter().any(|&b| b != 0);
            if separate {
                let mut object = ptr::null_mut();
                if factory.createInstance(
                    controller_cid.as_ptr().cast(),
                    IEditController::IID.as_ptr().cast(),
                    &mut object,
                ) == kResultOk
                    && let Some(controller) = ComPtr::from_raw(object.cast::<IEditController>())
                {
                    self.controller = Some(controller.clone());
                    self.separate_controller = true;
                    check(
                        controller.initialize(self._host.as_ptr()),
                        "controller initialize",
                    )?;
                    self.controller_initialized = true;
                }
            } else {
                self.controller = component.cast::<IEditController>();
            }

            if let Some(controller) = &self.controller {
                if self.separate_controller
                    && let (Some(a), Some(b)) = (
                        component.cast::<IConnectionPoint>(),
                        controller.cast::<IConnectionPoint>(),
                    )
                {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                    self.points = Some((a, b));
                }
                let handler = ComWrapper::new(ComponentHandler(Rc::clone(&self.handler)))
                    .to_com_ptr::<IComponentHandler>()
                    .ok_or("component handler")?;
                controller.setComponentHandler(handler.as_ptr());
                self._handler_object = Some(handler);
            }

            let component_state = decode(plugin.state.as_deref())?;
            let controller_state = decode(plugin.controller_state.as_deref())?;
            self.defaults = self.raw_states();
            if component_state.is_some() || controller_state.is_some() {
                // Read once the controller has the component's defaults too.
                self.restore_state(None, None);
                self.default_values = self.writable_values();
                self.restore_state(component_state, controller_state);
            } else {
                self.restore_state(None, None);
                self.default_values = self.writable_values();
            }
        }
        Ok(())
    }

    unsafe fn negotiate_buses(
        &mut self,
        component: &ComPtr<IComponent>,
        processor: &ComPtr<IAudioProcessor>,
    ) -> Result<(), String> {
        // SAFETY: live interfaces of this inactive plugin, on its thread.
        let (layout, channel_counts, _) = unsafe { negotiate_buses(component, processor)? };
        self.layout = layout;
        self.channel_counts = channel_counts;
        Ok(())
    }

    /// Applies saved state, or brings the controller in line with the
    /// component's defaults when there is none. `false` when the component
    /// refused its state.
    unsafe fn restore_state(
        &self,
        component_state: Option<Vec<u8>>,
        controller_state: Option<Vec<u8>>,
    ) -> bool {
        let Some(component) = &self.component else {
            return false;
        };
        let mut accepted = true;
        // SAFETY: SDK calls on live interfaces; streams outlive each call.
        unsafe {
            let bytes = match component_state {
                Some(bytes) => {
                    let (_stream, pointer) = state_stream(bytes.clone());
                    accepted = component.setState(pointer.as_ptr()) == kResultOk;
                    Some(bytes)
                }
                None => capture_state(|stream| component.getState(stream)),
            };
            if let Some(controller) = &self.controller {
                if let Some(bytes) = bytes {
                    let (_stream, pointer) = state_stream(bytes);
                    controller.setComponentState(pointer.as_ptr());
                }
                if let Some(bytes) = controller_state {
                    let (_stream, pointer) = state_stream(bytes);
                    controller.setState(pointer.as_ptr());
                }
            }
        }
        accepted
    }

    /// Reads the processor's latency again after the plugin said it changed
    /// (`kLatencyChanged`). VST3 allows `getLatencySamples` on the UI thread
    /// while processing, and yap does not compensate latency, so the audio
    /// path keeps running; only the reported figure changes. Returns the old
    /// and new values when they differ.
    pub(crate) fn reread_latency(&self) -> Option<(u32, u32)> {
        if !self.processing {
            // Read when processing is next set up.
            return None;
        }
        let processor = self.processor.as_ref()?;
        // SAFETY: an SDK call on a live interface on the plugin thread.
        let latency = unsafe { processor.getLatencySamples() };
        let old = self.latency.swap(latency, Ordering::AcqRel);
        (old != latency).then_some((old, latency))
    }

    /// Stops processing so the instance can wait to be reused. No node may
    /// be using it.
    pub(crate) fn park(&mut self) {
        // SAFETY: SDK calls on live interfaces on the plugin thread.
        unsafe { self.deactivate() };
        self.rate = None;
        self.latency.store(0, Ordering::Release);
    }

    /// Whether this instance is the same plugin as `plugin`.
    pub(crate) fn is_same_plugin(&self, plugin: &PluginRef) -> bool {
        self.plugin.path == plugin.path
            && self.plugin.class_id.eq_ignore_ascii_case(&plugin.class_id)
    }

    /// Turns a parked instance into `plugin`. It first goes back to the
    /// defaults it was created with, and every writable parameter is checked,
    /// because a plugin's state may not cover everything. `false` when it
    /// still differs: it must not be used, or settings from its last use would
    /// leak into the next.
    pub(crate) fn reuse(&mut self, plugin: &PluginRef) -> bool {
        if self.faulted().is_some() || self.in_use() {
            return false;
        }
        let (Ok(state), Ok(controller)) = (
            decode(plugin.state.as_deref()),
            decode(plugin.controller_state.as_deref()),
        ) else {
            return false;
        };
        let (default_state, default_controller) = self.defaults.clone();
        if default_state.as_ref().is_none_or(Vec::is_empty) {
            return false; // It keeps no state, so nothing can be reset.
        }
        let saved = state.is_some() || controller.is_some();
        // SAFETY: SDK calls on live interfaces on the plugin thread.
        let restored = unsafe {
            self.restore_state(default_state.clone(), default_controller)
                && self.has_default_values()
                && (!saved || self.restore_state(state.or(default_state), controller))
        };
        // Edits from its last use, or reported while its state was replaced,
        // must not reach the new one.
        *self.handler.link.borrow_mut() = ParameterLink::default();
        self.handler.edited.borrow_mut().clear();
        self.handler.restart_flags.set(0);
        self.plugin = PluginRef {
            state: None,
            controller_state: None,
            ..plugin.clone()
        };
        restored
    }

    /// Values of every parameter that can be changed, except the ones a plugin
    /// keeps to itself.
    fn writable_values(&self) -> Vec<(u32, f64)> {
        let Some(controller) = &self.controller else {
            return Vec::new();
        };
        let skip = ParameterInfo_::ParameterFlags_::kIsReadOnly;
        let mut values = Vec::new();
        // SAFETY: SDK calls on a live controller; out structs are zeroed PODs.
        unsafe {
            for index in 0..self.parameter_count() {
                let mut info: Vst::ParameterInfo = std::mem::zeroed();
                if controller.getParameterInfo(index, &mut info) == kResultOk
                    && info.flags & skip == 0
                {
                    values.push((info.id, controller.getParamNormalized(info.id)));
                }
            }
        }
        values
    }

    fn has_default_values(&self) -> bool {
        let values = self.writable_values();
        values.len() == self.default_values.len()
            && values
                .iter()
                .zip(&self.default_values)
                .all(|(now, then)| now.0 == then.0 && (now.1 - then.1).abs() < 1e-4)
    }

    /// Current component and controller state, base64-encoded.
    pub(crate) fn states(&self) -> (Option<String>, Option<String>) {
        let (component, controller) = self.raw_states();
        (
            component.map(|bytes| base64::encode(&bytes)),
            controller.map(|bytes| base64::encode(&bytes)),
        )
    }

    fn raw_states(&self) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        // SAFETY: SDK calls on live interfaces on the plugin thread.
        unsafe {
            let component = self
                .component
                .as_ref()
                .and_then(|component| capture_state(|stream| component.getState(stream)));
            let controller = self
                .controller
                .as_ref()
                .filter(|_| self.separate_controller)
                .and_then(|controller| capture_state(|stream| controller.getState(stream)));
            (component, controller)
        }
    }

    /// The exception code that ended one of its `process` calls, if any.
    pub(crate) fn faulted(&self) -> Option<u32> {
        match self.fault.load(Ordering::Acquire) {
            0 => None,
            code => Some(code),
        }
    }

    /// `true` while an audio node created from this instance is alive.
    pub(crate) fn in_use(&self) -> bool {
        Arc::strong_count(&self.lease) > 1
    }

    /// (Re)activates processing at `rate` and returns a node for the audio
    /// thread. The previous node must be gone.
    pub(crate) fn prepare_node(&mut self, rate: u32) -> Result<Box<dyn PluginNode>, String> {
        if self.in_use() {
            return Err("The plugin is still in use by the audio path".into());
        }
        if self.faulted().is_some() {
            return Err("The plugin crashed and was turned off".into());
        }
        let component = self.component.clone().ok_or("No component")?;
        let processor = self.processor.clone().ok_or("No processor")?;
        // SAFETY: SDK calls on live interfaces on the plugin thread; no node
        // exists, so the audio thread is not using the processor.
        unsafe {
            self.deactivate();
            let mut setup = ProcessSetup {
                processMode: ProcessModes_::kRealtime,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32,
                maxSamplesPerBlock: MAX_BLOCK_FRAMES as i32,
                sampleRate: f64::from(rate),
            };
            check(processor.setupProcessing(&mut setup), "setupProcessing")?;
            check(component.setActive(1), "setActive(true)")?;
            self.active = true;
            check_processing(processor.setProcessing(1), "setProcessing(true)")?;
            self.processing = true;
            self.latency
                .store(processor.getLatencySamples(), Ordering::Release);
        }
        self.rate = Some(rate);
        let (producer, consumer) = RingBuffer::new(PARAMETER_QUEUE);
        {
            let mut link = self.handler.link.borrow_mut();
            link.producer = Some(producer);
            link.flush();
        }
        Ok(Box::new(ProcessorNode::new(
            processor,
            &self.channel_counts,
            self.layout,
            consumer,
            Arc::clone(&self.lease),
            Arc::clone(&self.latency),
            rate,
            NodeGuard {
                key: crash_key(&self.plugin.id),
                site: Arc::clone(&self.crash_site),
                fault: Arc::clone(&self.fault),
            },
        )?))
    }

    unsafe fn deactivate(&mut self) {
        // SAFETY: SDK calls on live interfaces on the plugin thread.
        unsafe {
            if self.processing {
                self.processing = false;
                if let Some(processor) = &self.processor {
                    processor.setProcessing(0);
                }
            }
            if self.active {
                self.active = false;
                if let Some(component) = &self.component {
                    component.setActive(0);
                }
            }
        }
        self.handler.link.borrow_mut().producer = None;
    }

    pub(crate) fn parameter_count(&self) -> i32 {
        // SAFETY: SDK call on a live controller on the plugin thread.
        self.controller
            .as_ref()
            .map_or(0, |controller| unsafe { controller.getParameterCount() })
            .clamp(0, MAX_LISTED_PARAMETERS)
    }

    pub(crate) fn parameters(&self) -> Vec<ParameterInfo> {
        let Some(controller) = &self.controller else {
            return Vec::new();
        };
        let mut list = Vec::new();
        let units = self.unit_names();
        let mut step_names = MAX_LISTED_STEP_NAMES;
        // SAFETY: SDK calls on a live controller; out structs are zeroed PODs.
        unsafe {
            for index in 0..self.parameter_count() {
                let mut info: Vst::ParameterInfo = std::mem::zeroed();
                if controller.getParameterInfo(index, &mut info) != kResultOk {
                    continue;
                }
                let value = controller.getParamNormalized(info.id);
                let flags = info.flags;
                let steps = if (2..=MAX_LISTED_STEPS).contains(&info.stepCount)
                    && step_names > info.stepCount as usize
                {
                    step_names -= info.stepCount as usize + 1;
                    self.step_names(info.id, info.stepCount)
                } else {
                    Vec::new()
                };
                list.push(ParameterInfo {
                    id: info.id,
                    title: read_string128(&info.title),
                    units: read_string128(&info.units),
                    step_count: info.stepCount,
                    default_value: info.defaultNormalizedValue,
                    value,
                    text: self.text_for(info.id, value),
                    read_only: flags & ParameterInfo_::ParameterFlags_::kIsReadOnly != 0,
                    hidden: flags & ParameterInfo_::ParameterFlags_::kIsHidden != 0,
                    bypass: flags & ParameterInfo_::ParameterFlags_::kIsBypass != 0,
                    can_automate: flags & ParameterInfo_::ParameterFlags_::kCanAutomate != 0,
                    is_list: flags & ParameterInfo_::ParameterFlags_::kIsList != 0,
                    steps,
                    unit: units.get(&info.unitId).cloned().unwrap_or_default(),
                });
            }
        }
        list
    }

    /// The plugin's name for each step of a parameter, or nothing if it does
    /// not name one of them (some return the same number text for every value).
    fn step_names(&self, id: u32, step_count: i32) -> Vec<String> {
        let Some(controller) = &self.controller else {
            return Vec::new();
        };
        let mut names = Vec::with_capacity(step_count as usize + 1);
        for step in 0..=step_count {
            let value = f64::from(step) / f64::from(step_count);
            let mut text: String128 = [0; 128];
            // SAFETY: SDK call with writable String128 storage, on the plugin thread.
            if unsafe { controller.getParamStringByValue(id, value, &mut text) } != kResultOk {
                return Vec::new();
            }
            names.push(read_string128(&text));
        }
        // All steps alike tells nothing a slider wouldn't.
        if names.iter().all(|name| name == &names[0]) {
            return Vec::new();
        }
        names
    }

    /// Unit names by ID, each with its parents ("Compressor › Sidechain"), for
    /// controllers that implement `IUnitInfo`. The root unit is left out.
    fn unit_names(&self) -> HashMap<i32, String> {
        let mut names = HashMap::new();
        let Some(units) = self
            .controller
            .as_ref()
            .and_then(|controller| controller.cast::<IUnitInfo>())
        else {
            return names;
        };
        let mut found: HashMap<i32, (i32, String)> = HashMap::new();
        // SAFETY: SDK calls on the controller's own IUnitInfo; UnitInfo is a zeroed POD.
        unsafe {
            for index in 0..units.getUnitCount().clamp(0, MAX_LISTED_PARAMETERS) {
                let mut info: UnitInfo = std::mem::zeroed();
                if units.getUnitInfo(index, &mut info) == kResultOk {
                    found.insert(info.id, (info.parentUnitId, read_string128(&info.name)));
                }
            }
        }
        for &id in found.keys() {
            if id == kRootUnitId {
                continue;
            }
            let mut path = Vec::new();
            let mut current = id;
            // Bounded: a malformed tree with a cycle stops after a few levels.
            while current != kRootUnitId && path.len() < 8 {
                let Some((parent, name)) = found.get(&current) else {
                    break;
                };
                if !name.trim().is_empty() {
                    path.push(name.trim().to_owned());
                }
                current = *parent;
            }
            if !path.is_empty() {
                path.reverse();
                names.insert(id, path.join(" › "));
            }
        }
        names
    }

    pub(crate) fn text_for(&self, id: u32, value: f64) -> String {
        let Some(controller) = &self.controller else {
            return String::new();
        };
        let mut text: String128 = [0; 128];
        // SAFETY: SDK call with writable String128 storage.
        if unsafe { controller.getParamStringByValue(id, value, &mut text) } == kResultOk {
            read_string128(&text)
        } else {
            format!("{value:.3}")
        }
    }

    /// Changes a parameter from yap's own controls: the controller shows it and
    /// the processor receives it on its next block.
    pub(crate) fn set_parameter(&self, id: u32, value: f64) -> Result<String, String> {
        if !value.is_finite() {
            return Err("parameter values must be finite".into());
        }
        let value = value.clamp(0.0, 1.0);
        let controller = self
            .controller
            .as_ref()
            .ok_or("The plugin has no controller")?;
        // SAFETY: SDK call on a live controller on the plugin thread.
        unsafe { controller.setParamNormalized(id, value) };
        self.handler.link.borrow_mut().send(id, value);
        self.handler.dirty.store(true, Ordering::Relaxed);
        Ok(self.text_for(id, value))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if self.faulted().is_some() {
            // Never call back into a plugin that crashed: its state cannot be
            // trusted. The host leaks faulted instances instead of dropping
            // them; this is the last line of defence.
            return;
        }
        // SAFETY: tear-down in SDK order on the plugin thread. No node exists
        // (the host only drops idle instances), and the module outlives this.
        unsafe {
            self.deactivate();
            if let Some((a, b)) = self.points.take() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(controller) = &self.controller {
                controller.setComponentHandler(ptr::null_mut());
                if self.controller_initialized {
                    controller.terminate();
                }
            }
            if self.component_initialized
                && let Some(component) = &self.component
            {
                component.terminate();
            }
        }
        self.controller = None;
        self.processor = None;
        self.component = None;
        self._handler_object = None;
    }
}

fn decode(text: Option<&str>) -> Result<Option<Vec<u8>>, String> {
    text.filter(|text| !text.is_empty())
        .map(|text| {
            base64::decode(text).ok_or_else(|| "Saved plugin state is not valid base64".to_owned())
        })
        .transpose()
}

/// One parameter change, delivered as a single point at offset 0.
#[derive(Default)]
struct Point {
    id: Cell<u32>,
    value: Cell<f64>,
}

impl Class for Point {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Point {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }
    unsafe fn getPointCount(&self) -> int32 {
        1
    }
    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        if index != 0 || offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: checked non-null out pointers.
        unsafe {
            *offset = 0;
            *value = self.value.get();
        }
        kResultOk
    }
    unsafe fn addPoint(&self, _offset: int32, _value: ParamValue, index: *mut int32) -> tresult {
        if !index.is_null() {
            // SAFETY: checked non-null out pointer.
            unsafe { *index = -1 };
        }
        kResultFalse
    }
}

/// Fixed-capacity input parameter changes, refilled before every block.
struct Changes {
    points: Vec<(ComWrapper<Point>, ComPtr<IParamValueQueue>)>,
    count: Cell<usize>,
}

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.count.get() as int32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        match usize::try_from(index) {
            // Borrowed for this process call; no AddRef, per the SDK.
            Ok(index) if index < self.count.get() => self.points[index].1.as_ptr(),
            _ => ptr::null_mut(),
        }
    }
    unsafe fn addParameterData(
        &self,
        _id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if !index.is_null() {
            // SAFETY: checked non-null out pointer.
            unsafe { *index = -1 };
        }
        ptr::null_mut()
    }
}

impl Changes {
    fn new() -> Self {
        Self {
            points: (0..MAX_CHANGES_PER_BLOCK)
                .map(|_| {
                    let point = ComWrapper::new(Point::default());
                    let pointer = point.to_com_ptr::<IParamValueQueue>().expect("queue");
                    (point, pointer)
                })
                .collect(),
            count: Cell::new(0),
        }
    }

    /// Moves queued edits into the change list; later edits of the same
    /// parameter replace earlier ones. Real-time safe.
    fn fill(&self, queue: &mut Consumer<(u32, f64)>) {
        let mut count = 0;
        while let Ok(&(id, value)) = queue.peek() {
            let existing = self.points[..count]
                .iter()
                .position(|(p, _)| p.id.get() == id);
            match existing {
                Some(index) => self.points[index].0.value.set(value),
                None if count < self.points.len() => {
                    self.points[count].0.id.set(id);
                    self.points[count].0.value.set(value);
                    count += 1;
                }
                None => break,
            }
            let _ = queue.pop();
        }
        self.count.set(count);
    }
}

/// What a node needs to contain its plugin's faults.
struct NodeGuard {
    /// [`crash_key`] of the instance, for the crash site.
    key: u64,
    site: Arc<CrashSite>,
    /// Shared with the instance; set to the exception code on a fault.
    fault: Arc<AtomicU32>,
}

/// The audio-thread side of one plugin instance.
pub(crate) struct ProcessorNode {
    /// Not released if the plugin faulted: releasing calls into it.
    processor: ManuallyDrop<ComPtr<IAudioProcessor>>,
    guard: NodeGuard,
    faulted: bool,
    layout: MainLayout,
    // Planar buffers; the bus descriptors point into these heap allocations.
    input: [Box<[f32]>; 2],
    output: [Box<[f32]>; 2],
    input_buses: BusBuffers,
    output_buses: BusBuffers,
    parameters: Consumer<(u32, f64)>,
    changes: ComWrapper<Changes>,
    changes_pointer: ComPtr<IParameterChanges>,
    context: ProcessContext,
    position: i64,
    /// The instance's reported latency, kept current by the plugin thread.
    latency: Arc<AtomicU32>,
    _lease: Arc<()>,
}

// SAFETY: the node is created on the plugin thread and then owned by exactly
// one thread at a time (the audio thread while installed). Its COM objects and
// Cells are never shared between threads; the plugin's processor is designed
// to be called from the audio thread.
unsafe impl Send for ProcessorNode {}

impl ProcessorNode {
    #[allow(clippy::too_many_arguments)]
    fn new(
        processor: ComPtr<IAudioProcessor>,
        channel_counts: &[Vec<i32>; 2],
        layout: MainLayout,
        parameters: Consumer<(u32, f64)>,
        lease: Arc<()>,
        latency: Arc<AtomicU32>,
        rate: u32,
        guard: NodeGuard,
    ) -> Result<Self, String> {
        let mut input = [
            vec![0.0f32; MAX_BLOCK_FRAMES].into_boxed_slice(),
            vec![0.0f32; MAX_BLOCK_FRAMES].into_boxed_slice(),
        ];
        let mut output = [
            vec![0.0f32; MAX_BLOCK_FRAMES].into_boxed_slice(),
            vec![0.0f32; MAX_BLOCK_FRAMES].into_boxed_slice(),
        ];
        let input_buses = BusBuffers::new(
            &channel_counts[0],
            [input[0].as_mut_ptr(), input[1].as_mut_ptr()],
        )?;
        let output_buses = BusBuffers::new(
            &channel_counts[1],
            [output[0].as_mut_ptr(), output[1].as_mut_ptr()],
        )?;
        let changes = ComWrapper::new(Changes::new());
        let changes_pointer = changes
            .to_com_ptr::<IParameterChanges>()
            .ok_or("parameter changes")?;
        // SAFETY: ProcessContext is a plain C struct; zero is a valid start.
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        context.sampleRate = f64::from(rate);
        context.tempo = 120.0;
        context.timeSigNumerator = 4;
        context.timeSigDenominator = 4;
        context.state = (ProcessContext_::StatesAndFlags_::kPlaying
            | ProcessContext_::StatesAndFlags_::kTempoValid
            | ProcessContext_::StatesAndFlags_::kTimeSigValid) as u32;
        Ok(Self {
            processor: ManuallyDrop::new(processor),
            guard,
            faulted: false,
            layout,
            input,
            output,
            input_buses,
            output_buses,
            parameters,
            changes,
            changes_pointer,
            context,
            position: 0,
            latency,
            _lease: lease,
        })
    }
}

impl PluginNode for ProcessorNode {
    fn latency(&self) -> u32 {
        // A faulted plugin passes audio straight through.
        if self.faulted {
            0
        } else {
            self.latency.load(Ordering::Relaxed)
        }
    }

    fn process(&mut self, stereo: &mut [f32]) {
        let frames = (stereo.len() / 2).min(MAX_BLOCK_FRAMES);
        if frames == 0 || self.faulted {
            // A faulted plugin is bypassed: audio passes through untouched.
            return;
        }
        let [in_left, in_right] = &mut self.input;
        self.layout.split(
            &stereo[..frames * 2],
            &mut in_left[..frames],
            &mut in_right[..frames],
        );
        self.changes.fill(&mut self.parameters);
        self.input_buses.descriptors[0].silenceFlags = 0;
        self.output_buses.descriptors[0].silenceFlags = 0;
        self.context.projectTimeSamples = self.position;
        self.context.continousTimeSamples = self.position;
        self.context.projectTimeMusic = self.position as f64 / self.context.sampleRate * 2.0;
        let mut data = ProcessData {
            processMode: ProcessModes_::kRealtime,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32,
            numSamples: frames as i32,
            numInputs: self.input_buses.descriptors.len() as i32,
            numOutputs: self.output_buses.descriptors.len() as i32,
            inputs: self.input_buses.descriptors.as_mut_ptr(),
            outputs: self.output_buses.descriptors.as_mut_ptr(),
            inputParameterChanges: if self.changes.count.get() > 0 {
                self.changes_pointer.as_ptr()
            } else {
                ptr::null_mut()
            },
            outputParameterChanges: ptr::null_mut(),
            inputEvents: ptr::null_mut(),
            outputEvents: ptr::null_mut(),
            processContext: &mut self.context,
        };
        let this = self.processor.as_ptr();
        self.guard.site.enter_audio(self.guard.key);
        // SAFETY: `this` is the live processor and its vtable's `process` has
        // the signature the guard expects; every pointer in `data` refers to
        // buffers owned by this node that stay alive and unaliased for the call.
        let outcome = unsafe {
            guarded_process(
                (*(*this).vtbl).process as *const std::ffi::c_void,
                this.cast(),
                (&raw mut data).cast(),
            )
        };
        self.guard.site.leave_audio();
        self.changes.count.set(0);
        self.position += frames as i64;
        let result = match outcome {
            Ok(result) => result,
            Err(code) => {
                // The block passes through dry: the plugin wrote only to this
                // node's own output buffers, which are discarded.
                self.faulted = true;
                self.guard.fault.store(code, Ordering::Release);
                return;
            }
        };
        if result != kResultOk {
            return; // Leave the input untouched rather than emit garbage.
        }
        let silence = self.output_buses.descriptors[0].silenceFlags;
        let [out_left, out_right] = &self.output;
        self.layout.merge(
            &out_left[..frames],
            &out_right[..frames],
            silence,
            &mut stereo[..frames * 2],
        );
    }
}

impl Drop for ProcessorNode {
    fn drop(&mut self) {
        if !self.faulted {
            // SAFETY: dropped exactly once, here.
            unsafe { ManuallyDrop::drop(&mut self.processor) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_edits_wait_while_no_node_exists_and_flush_in_order() {
        let mut link = ParameterLink::default();
        link.send(1, 0.25);
        link.send(1, 0.5);
        link.send(2, 1.0);
        assert_eq!(link.pending.len(), 2, "latest value per parameter is kept");
        let (producer, mut consumer) = RingBuffer::new(8);
        link.producer = Some(producer);
        link.flush();
        let mut got: Vec<_> = std::iter::from_fn(|| consumer.pop().ok()).collect();
        got.sort_by_key(|(id, _)| *id);
        assert_eq!(got, [(1, 0.5), (2, 1.0)]);
    }

    #[test]
    fn change_lists_coalesce_per_parameter_and_respect_capacity() {
        let changes = ComWrapper::new(Changes::new());
        let (mut producer, mut consumer) = RingBuffer::new(512);
        producer.push((7, 0.1)).unwrap();
        producer.push((7, 0.9)).unwrap();
        for id in 0..80u32 {
            producer.push((100 + id, 0.5)).unwrap();
        }
        changes.fill(&mut consumer);
        assert_eq!(changes.count.get(), MAX_CHANGES_PER_BLOCK);
        assert_eq!(changes.points[0].0.id.get(), 7);
        assert_eq!(changes.points[0].0.value.get(), 0.9);
        assert_eq!(
            consumer.slots(),
            81 - MAX_CHANGES_PER_BLOCK,
            "the rest wait"
        );
        // SAFETY: valid change list and out pointers.
        unsafe {
            let list = changes.to_com_ptr::<IParameterChanges>().unwrap();
            assert_eq!(list.getParameterCount(), MAX_CHANGES_PER_BLOCK as i32);
            assert!(
                list.getParameterData(MAX_CHANGES_PER_BLOCK as i32)
                    .is_null()
            );
            let queue = vst3::ComRef::from_raw(list.getParameterData(0)).unwrap();
            let (mut offset, mut value) = (9, 0.0);
            assert_eq!(queue.getPoint(0, &mut offset, &mut value), kResultOk);
            assert_eq!((queue.getParameterId(), offset, value), (7, 0, 0.9));
        }
    }
}
