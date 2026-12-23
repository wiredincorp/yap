//! Live VST3 hosting.
//!
//! One dedicated plugin thread owns every plugin instance, its controller and
//! its editor window, as the VST3 threading model requires: everything except
//! audio processing happens on that thread. Processing happens on the capture
//! thread through [`micchain_core::chain::PluginNode`]s created here.
//!
//! The thread runs a Win32 message loop (plugin editors need one). Requests
//! arrive through a channel and a message to a message-only window, which
//! keeps working while a plugin runs a modal loop.

mod base64;
mod com;
pub mod crash;
mod editor;
mod health;
mod instance;

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context, Poll, Wake};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use micchain_core::chain::{PluginNode, PluginRef};
use serde::Serialize;
use serde_json::json;
use tokio::sync::{broadcast, oneshot};
use vst3::ComWrapper;
use vst3::Steinberg::FUnknown;
use vst3::Steinberg::Vst::RestartFlags_;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    KillTimer, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_DESTROY, WM_TIMER, WNDCLASSW,
};
use windows::core::w;

pub use crash::{CrashSite, LastCrashSite};
pub use editor::EditorSize;
pub use health::STALLED;
pub use instance::ParameterInfo;

use crate::plugin_probe::Module;
use crate::protocol::Outgoing;
use crate::{info, warn};
use health::Health;
use instance::Instance;

/// Wakes the plugin thread to run queued requests.
const WM_REQUESTS: u32 = WM_APP + 10;
/// Housekeeping: parameter events, closed editors, deferred unloads.
const TICK_MS: u32 = 50;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedPlugin {
    pub id: String,
    /// What the processor reported when this was last refreshed; see
    /// [`LoadedPlugin::current_latency`].
    pub latency_samples: u32,
    pub parameter_count: i32,
    pub has_controller: bool,
    /// How the plugin's main buses carry the stereo signal.
    pub layout: crate::plugin_probe::MainLayout,
    /// Non-zero once the instance's audio processing raised an exception
    /// (the exception code). Written by the audio thread.
    #[serde(skip)]
    pub fault: Arc<AtomicU32>,
    /// The instance's latency as it reports it now. Written by the plugin
    /// thread when the plugin says its latency changed.
    #[serde(skip)]
    pub latency: Arc<AtomicU32>,
}

impl LoadedPlugin {
    /// The exception code that ended the instance's processing, if any.
    pub fn fault(&self) -> Option<u32> {
        match self.fault.load(Ordering::Acquire) {
            0 => None,
            code => Some(code),
        }
    }

    /// The latency the instance reports now, in samples.
    pub fn current_latency(&self) -> u32 {
        self.latency.load(Ordering::Acquire)
    }
}

/// What requests to an instance that crashed get.
const CRASHED: &str = "The plugin crashed and was turned off";

type Reply<T> = oneshot::Sender<Result<T, String>>;

/// Component and controller state (base64) per instance ID.
pub type PluginStates = HashMap<String, (Option<String>, Option<String>)>;

enum Request {
    Load(PluginRef, Reply<LoadedPlugin>),
    Node(String, u32, Reply<Box<dyn PluginNode>>),
    Unload(String),
    States(Reply<PluginStates>),
    OpenEditor(String, Reply<()>),
    EmbedEditor(String, isize, (i32, i32), Reply<EditorSize>),
    ResizeEditor(String, (i32, i32), Reply<EditorSize>),
    PlaceEditor(
        String,
        (i32, i32),
        Option<(i32, i32, i32, i32)>,
        bool,
        Reply<()>,
    ),
    CloseEditor(String, bool, Reply<bool>),
    Parameters(String, Reply<Vec<ParameterInfo>>),
    SetParameter(String, u32, f64, Reply<String>),
    Shutdown(oneshot::Sender<()>),
    /// Stands in for a plugin that hangs until it hears from the test.
    #[cfg(test)]
    Hang(mpsc::Receiver<()>),
}

/// How long the plugin thread may take over a request before the caller goes
/// on without the answer.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Big plugins read their sounds from disk while they load.
    load: Duration,
    other: Duration,
}

const LIMITS: Limits = Limits {
    load: Duration::from_secs(15),
    other: Duration::from_secs(5),
};

const STOPPED: &str = "the plugin host has stopped";

/// Waits for a reply on a thread that may block.
fn receive<T>(mut response: oneshot::Receiver<T>, limit: Duration) -> Option<Result<T, ()>> {
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Arc::new(Unpark(thread::current())).into();
    let mut context = Context::from_waker(&waker);
    let deadline = Instant::now() + limit;
    loop {
        if let Poll::Ready(result) = Pin::new(&mut response).poll(&mut context) {
            return Some(result.map_err(|_| ()));
        }
        let left = deadline.checked_duration_since(Instant::now())?;
        thread::park_timeout(left);
    }
}

/// Handle to the plugin thread. Cheap to clone.
#[derive(Clone)]
pub struct PluginHost {
    inner: Arc<Inner>,
}

struct Inner {
    requests: mpsc::Sender<Request>,
    window: isize,
    dirty: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    health: Arc<Health>,
    limits: Limits,
}

impl PluginHost {
    /// Starts the plugin thread. `events` receives protocol event lines for
    /// parameter edits made in plugin editors and for editors being closed.
    pub fn start(events: broadcast::Sender<Arc<str>>) -> std::io::Result<Self> {
        Self::start_with(events, CrashSite::in_memory())
    }

    /// Like [`PluginHost::start`], recording every call into a plugin in
    /// `crash_site` so a crash can be traced to its instance afterwards.
    pub fn start_with(
        events: broadcast::Sender<Arc<str>>,
        crash_site: Arc<CrashSite>,
    ) -> std::io::Result<Self> {
        Self::start_limited(events, crash_site, LIMITS)
    }

    fn start_limited(
        events: broadcast::Sender<Arc<str>>,
        crash_site: Arc<CrashSite>,
        limits: Limits,
    ) -> std::io::Result<Self> {
        let health = Arc::new(Health::default());
        let site = Arc::clone(&crash_site);
        let (requests, inbox) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let dirty = Arc::new(AtomicBool::new(false));
        let thread = {
            let dirty = Arc::clone(&dirty);
            let health = Arc::clone(&health);
            thread::Builder::new()
                .name("yap-plugins".into())
                .spawn(move || {
                    health.adopt();
                    plugin_thread(inbox, ready_tx, events, dirty, crash_site);
                })?
        };
        let window = ready_rx
            .recv()
            .map_err(|_| std::io::Error::other("the plugin thread exited during startup"))?
            .map_err(std::io::Error::other)?;
        health::watch(Arc::downgrade(&health), site);
        Ok(Self {
            inner: Arc::new(Inner {
                requests,
                window,
                dirty,
                thread: Mutex::new(Some(thread)),
                health,
                limits,
            }),
        })
    }

    fn send(&self, request: Request) -> Result<(), String> {
        self.inner
            .requests
            .send(request)
            .map_err(|_| STOPPED.to_owned())?;
        // SAFETY: posts to the host's message-only window.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.inner.window as *mut _)),
                WM_REQUESTS,
                WPARAM(0),
                LPARAM(0),
            );
        }
        Ok(())
    }

    async fn ask<T>(&self, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
        self.ask_within(self.inner.limits.other, request).await
    }

    async fn ask_within<T>(
        &self,
        limit: Duration,
        request: impl FnOnce(Reply<T>) -> Request,
    ) -> Result<T, String> {
        if self.stalled() {
            return Err(STALLED.to_owned());
        }
        let (reply, response) = oneshot::channel();
        self.send(request(reply))?;
        match tokio::time::timeout(limit, response).await {
            Ok(answer) => answer.map_err(|_| STOPPED.to_owned())?,
            Err(_) => Err(self.gave_up()),
        }
    }

    fn gave_up(&self) -> String {
        warn!("a plugin has not answered in time; going on without it");
        self.inner.health.missed();
        STALLED.to_owned()
    }

    /// Whether the plugin thread is still busy with a request that took too
    /// long. Every request fails until it is done.
    pub fn stalled(&self) -> bool {
        self.inner.health.stalled()
    }

    /// Whether instance `id` is the one the plugin thread hangs in.
    pub fn hangs_in(&self, id: &str) -> bool {
        self.inner.health.hung_in() == Some(crash::crash_key(id))
    }

    /// Whether the plugin thread hangs at all.
    pub fn is_hung(&self) -> bool {
        self.inner.health.hung_in().is_some()
    }

    /// Creates the instance if it does not exist yet. Idempotent per ID. One
    /// that takes too long is created all the same, for the next call to find.
    pub async fn load(&self, plugin: PluginRef) -> Result<LoadedPlugin, String> {
        self.ask_within(self.inner.limits.load, |reply| Request::Load(plugin, reply))
            .await
    }

    /// Activates the instance at `rate` and returns its audio node. Blocking
    /// variant for use while an audio path is being opened.
    pub fn node_blocking(&self, id: &str, rate: u32) -> Result<Box<dyn PluginNode>, String> {
        if self.stalled() {
            return Err(STALLED.to_owned());
        }
        let (reply, response) = oneshot::channel();
        self.send(Request::Node(id.to_owned(), rate, reply))?;
        match receive(response, self.inner.limits.other) {
            Some(answer) => answer.map_err(|()| STOPPED.to_owned())?,
            None => Err(self.gave_up()),
        }
    }

    pub async fn node(&self, id: &str, rate: u32) -> Result<Box<dyn PluginNode>, String> {
        self.ask(|reply| Request::Node(id.to_owned(), rate, reply))
            .await
    }

    /// Releases the instance once audio no longer uses it.
    pub fn unload(&self, id: &str) {
        let _ = self.send(Request::Unload(id.to_owned()));
    }

    /// Current state of every loaded instance, base64, by instance ID. Empty
    /// while a plugin does not answer.
    pub async fn states(&self) -> PluginStates {
        self.ask(Request::States).await.unwrap_or_default()
    }

    pub async fn open_editor(&self, id: &str) -> Result<(), String> {
        self.ask(|reply| Request::OpenEditor(id.to_owned(), reply))
            .await
    }

    /// Embeds the plugin's editor in the app window `parent` at `position`
    /// (physical pixels in its client area). It stays hidden until placed.
    pub async fn embed_editor(
        &self,
        id: &str,
        parent: isize,
        position: (i32, i32),
    ) -> Result<EditorSize, String> {
        self.ask(|reply| Request::EmbedEditor(id.to_owned(), parent, position, reply))
            .await
    }

    /// Fits a resizable embedded editor to `size` physical pixels.
    pub async fn resize_editor(&self, id: &str, size: (i32, i32)) -> Result<EditorSize, String> {
        self.ask(|reply| Request::ResizeEditor(id.to_owned(), size, reply))
            .await
    }

    /// Moves, clips and shows or hides an embedded editor.
    pub async fn place_editor(
        &self,
        id: &str,
        position: (i32, i32),
        clip: Option<(i32, i32, i32, i32)>,
        visible: bool,
    ) -> Result<(), String> {
        self.ask(|reply| Request::PlaceEditor(id.to_owned(), position, clip, visible, reply))
            .await
    }

    pub async fn close_editor(&self, id: &str) -> Result<bool, String> {
        self.ask(|reply| Request::CloseEditor(id.to_owned(), false, reply))
            .await
    }

    /// Closes the plugin's editor only if it is embedded in the app.
    pub async fn close_embedded_editor(&self, id: &str) -> Result<bool, String> {
        self.ask(|reply| Request::CloseEditor(id.to_owned(), true, reply))
            .await
    }

    pub async fn parameters(&self, id: &str) -> Result<Vec<ParameterInfo>, String> {
        self.ask(|reply| Request::Parameters(id.to_owned(), reply))
            .await
    }

    pub async fn set_parameter(
        &self,
        id: &str,
        parameter: u32,
        value: f64,
    ) -> Result<String, String> {
        self.ask(|reply| Request::SetParameter(id.to_owned(), parameter, value, reply))
            .await
    }

    /// `true` once since a plugin's state changed through its editor or yap's controls.
    pub fn take_dirty(&self) -> bool {
        self.inner.dirty.swap(false, Ordering::Relaxed)
    }

    /// Closes editors, releases every instance and stops the thread. `false`
    /// when a plugin hangs: then the thread is left as it is.
    pub async fn shutdown(&self) -> bool {
        if self.stalled() {
            return false;
        }
        let (reply, response) = oneshot::channel();
        if self.send(Request::Shutdown(reply)).is_ok()
            && tokio::time::timeout(self.inner.limits.load, response)
                .await
                .is_err()
        {
            self.gave_up();
            return false;
        }
        let thread = self.inner.thread.lock().unwrap().take();
        if let Some(thread) = thread {
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
        true
    }
}

/// An instance no chain uses any more, kept for the next chain that does.
///
/// Switching presets gives every plugin a new instance. Creating one takes
/// hundreds of milliseconds for many plugins, and some never give back all
/// they allocate: RC-20 Retro Color leaves 10,000 event handles behind for
/// each instance, even though it is fully released. Reuse keeps the number of
/// instances ever created close to the number used at once.
struct Parked {
    instance: Instance,
    since: Instant,
}

/// Parked instances of one plugin, and of all plugins together. They hold
/// memory, so only a few wait, and only for so long.
const MAX_PARKED_PER_PLUGIN: usize = 1;
const MAX_PARKED: usize = 4;
const PARKED_FOR: Duration = Duration::from_secs(5 * 60);

struct HostState {
    host: vst3::ComPtr<FUnknown>,
    modules: HashMap<PathBuf, Rc<Module>>,
    instances: HashMap<String, Instance>,
    /// Instances waiting for their audio node to be released.
    unloading: Vec<String>,
    /// Oldest first.
    parked: Vec<Parked>,
    events: broadcast::Sender<Arc<str>>,
    dirty: Arc<AtomicBool>,
    inbox: mpsc::Receiver<Request>,
    stopping: bool,
    crash_site: Arc<CrashSite>,
}

thread_local! {
    static STATE: RefCell<Option<HostState>> = const { RefCell::new(None) };
}

fn plugin_thread(
    inbox: mpsc::Receiver<Request>,
    ready: mpsc::Sender<Result<isize, String>>,
    events: broadcast::Sender<Arc<str>>,
    dirty: Arc<AtomicBool>,
    crash_site: Arc<CrashSite>,
) {
    // SAFETY: thread setup for a UI thread that hosts plugin windows.
    unsafe {
        if let Err(error) = OleInitialize(None) {
            let _ = ready.send(Err(format!("OleInitialize failed: {error}")));
            return;
        }
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let window = match create_message_window() {
        Ok(window) => window,
        Err(error) => {
            let _ = ready.send(Err(error));
            // SAFETY: balances OleInitialize above.
            unsafe { OleUninitialize() };
            return;
        }
    };
    editor::set_notify(window.0 as isize, WM_REQUESTS);
    let host = ComWrapper::new(com::HostApp)
        .to_com_ptr::<FUnknown>()
        .expect("host implements FUnknown");
    STATE.with(|state| {
        *state.borrow_mut() = Some(HostState {
            host,
            modules: HashMap::new(),
            instances: HashMap::new(),
            unloading: Vec::new(),
            parked: Vec::new(),
            events,
            dirty,
            inbox,
            stopping: false,
            crash_site: Arc::clone(&crash_site),
        });
    });
    let _ = ready.send(Ok(window.0 as isize));

    // SAFETY: timer and message loop on this thread's own window.
    unsafe {
        SetTimer(Some(window), 1, TICK_MS, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            let _scope = editor::message_scope(&crash_site, message.hwnd);
            DispatchMessageW(&message);
        }
        let _ = KillTimer(Some(window), 1);
    }
    STATE.with(|state| {
        if let Some(mut host) = state.borrow_mut().take() {
            host.release_all();
        }
    });
    // SAFETY: balances OleInitialize above.
    unsafe { OleUninitialize() };
}

fn create_message_window() -> Result<HWND, String> {
    // SAFETY: registers a class and creates a message-only window on this thread.
    unsafe {
        let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class_name = w!("YapPluginHost");
        let class = WNDCLASSW {
            lpfnWndProc: Some(host_window_proc),
            hInstance: module.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("yap plugin host"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(module.into()),
            None,
        )
        .map_err(|e| format!("could not create the plugin host window: {e}"))
    }
}

unsafe extern "system" fn host_window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_REQUESTS | WM_TIMER => {
            Health::beat();
            // A plugin may pump messages from inside a call the host makes
            // (a modal dialog, for example). Skip re-entrant wake-ups; queued
            // requests run on the next one.
            let stop = STATE.with(|state| {
                let Ok(mut state) = state.try_borrow_mut() else {
                    return false;
                };
                let Some(host) = state.as_mut() else {
                    return false;
                };
                Health::serving();
                host.run_requests();
                if message == WM_TIMER {
                    host.tick();
                } else {
                    host.report_closed_editors();
                }
                host.stopping
            });
            if stop {
                // SAFETY: ends this thread's message loop.
                unsafe {
                    let _ = DestroyWindow(window);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: default processing for everything else.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

impl HostState {
    fn run_requests(&mut self) {
        while let Ok(request) = self.inbox.try_recv() {
            match request {
                Request::Load(plugin, reply) => {
                    let _ = reply.send(self.load(&plugin));
                }
                Request::Node(id, rate, reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let result = match self.instances.get_mut(&id) {
                        Some(instance) => instance.prepare_node(rate),
                        None => Err("The plugin is not loaded".into()),
                    };
                    let _ = reply.send(result);
                }
                Request::Unload(id) => {
                    if !self.unloading.contains(&id) {
                        self.unloading.push(id);
                    }
                    self.finish_unloads();
                }
                Request::States(reply) => {
                    let states = self
                        .instances
                        .iter()
                        .filter(|(_, instance)| instance.faulted().is_none())
                        .map(|(id, instance)| {
                            let _scope = self.crash_site.plugin_scope(id);
                            (id.clone(), instance.states())
                        })
                        .collect();
                    let _ = reply.send(Ok(states));
                }
                Request::OpenEditor(id, reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let result = match self.live(&id) {
                        Ok(instance) => match &instance.controller {
                            Some(controller) => {
                                editor::open(&id, &instance.plugin.name, controller).inspect(|()| {
                                    self.emit(event_editor(&id, true, false));
                                })
                            }
                            None => Err("This plugin has no editor window".into()),
                        },
                        Err(error) => Err(error),
                    };
                    let _ = reply.send(result);
                }
                Request::EmbedEditor(id, parent, position, reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let result = match self.live(&id) {
                        Ok(instance) => match &instance.controller {
                            Some(controller) => editor::embed(
                                &id,
                                &instance.plugin.name,
                                controller,
                                parent,
                                position,
                            )
                            .inspect(|_| self.emit(event_editor(&id, true, true))),
                            None => Err("This plugin has no editor window".into()),
                        },
                        Err(error) => Err(error),
                    };
                    if reply.send(result).is_err() && editor::close_embedded(&id) {
                        // The app stopped waiting for it.
                        self.emit(event_editor(&id, false, false));
                    }
                }
                Request::ResizeEditor(id, (width, height), reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let _ = reply.send(editor::resize(&id, width, height));
                }
                Request::PlaceEditor(id, position, clip, visible, reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let _ = reply.send(editor::place(&id, position, clip, visible));
                }
                Request::CloseEditor(id, embedded_only, reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let closed = if embedded_only {
                        editor::close_embedded(&id)
                    } else {
                        editor::close(&id)
                    };
                    if closed {
                        self.emit(event_editor(&id, false, false));
                    }
                    let _ = reply.send(Ok(closed));
                }
                Request::Parameters(id, reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let result = self.live(&id).map(Instance::parameters);
                    let _ = reply.send(result);
                }
                Request::SetParameter(id, parameter, value, reply) => {
                    let _scope = self.crash_site.plugin_scope(&id);
                    let result = self
                        .live(&id)
                        .and_then(|instance| instance.set_parameter(parameter, value));
                    let _ = reply.send(result);
                }
                Request::Shutdown(reply) => {
                    self.release_all();
                    self.stopping = true;
                    let _ = reply.send(());
                }
                #[cfg(test)]
                Request::Hang(until) => {
                    let _ = until.recv();
                }
            }
        }
    }

    /// An instance that may be called: loaded and not crashed.
    fn live(&self, id: &str) -> Result<&Instance, String> {
        match self.instances.get(id) {
            Some(instance) if instance.faulted().is_some() => Err(CRASHED.into()),
            Some(instance) => Ok(instance),
            None => Err("The plugin is not loaded".into()),
        }
    }

    fn load(&mut self, plugin: &PluginRef) -> Result<LoadedPlugin, String> {
        if plugin.id.is_empty() {
            return Err("A plugin instance needs an ID".into());
        }
        let _scope = self.crash_site.plugin_scope(&plugin.id);
        if self
            .instances
            .get(&plugin.id)
            .is_some_and(|instance| instance.faulted().is_some())
        {
            // A retry of an instance that crashed. The old one is never called
            // or freed, so it can be set aside even while its (bypassing)
            // node is still draining out of the audio path.
            if editor::close(&plugin.id) {
                self.emit(event_editor(&plugin.id, false, false));
            }
            if let Some(crashed) = self.instances.remove(&plugin.id) {
                std::mem::forget(crashed);
            }
        }
        if !self.instances.contains_key(&plugin.id) {
            // A removed instance coming back before its release finished.
            self.unloading.retain(|id| *id != plugin.id);
            let instance = match self.unpark(plugin) {
                Some(instance) => instance,
                None => self.create(plugin)?,
            };
            self.instances.insert(plugin.id.clone(), instance);
        }
        let instance = &self.instances[&plugin.id];
        Ok(LoadedPlugin {
            id: plugin.id.clone(),
            latency_samples: instance.latency.load(Ordering::Acquire),
            parameter_count: instance.parameter_count(),
            has_controller: instance.controller.is_some(),
            layout: instance.layout,
            fault: Arc::clone(&instance.fault),
            latency: Arc::clone(&instance.latency),
        })
    }

    fn create(&mut self, plugin: &PluginRef) -> Result<Instance, String> {
        let path = PathBuf::from(&plugin.path);
        let module = match self.modules.get(&path) {
            Some(module) => Rc::clone(module),
            None => {
                let module = Rc::new(Module::load(&path)?);
                self.modules.insert(path, Rc::clone(&module));
                module
            }
        };
        let instance = Instance::create(
            plugin,
            module,
            self.host.clone(),
            Arc::clone(&self.dirty),
            Arc::clone(&self.crash_site),
        )?;
        info!("plugin loaded: '{}' ({})", plugin.name, plugin.path);
        Ok(instance)
    }

    /// A parked instance of the same plugin, set up as `plugin`.
    fn unpark(&mut self, plugin: &PluginRef) -> Option<Instance> {
        while let Some(index) = self
            .parked
            .iter()
            .rposition(|parked| parked.instance.is_same_plugin(plugin))
        {
            let mut instance = self.parked.remove(index).instance;
            if instance.reuse(plugin) {
                info!("plugin reused: '{}'", plugin.name);
                return Some(instance);
            }
            self.destroy(instance);
        }
        None
    }

    /// Keeps an idle instance for reuse and releases the ones over the limits.
    fn park(&mut self, mut instance: Instance) {
        instance.park();
        let same = |parked: &Parked| parked.instance.is_same_plugin(&instance.plugin);
        let siblings = self.parked.iter().filter(|parked| same(parked)).count();
        let excess = if siblings >= MAX_PARKED_PER_PLUGIN {
            self.parked.iter().position(same)
        } else if self.parked.len() >= MAX_PARKED {
            Some(0)
        } else {
            None
        };
        self.parked.push(Parked {
            instance,
            since: Instant::now(),
        });
        if let Some(index) = excess {
            let oldest = self.parked.remove(index);
            self.destroy(oldest.instance);
        }
    }

    fn release_expired(&mut self) {
        while self
            .parked
            .first()
            .is_some_and(|parked| parked.since.elapsed() >= PARKED_FOR)
        {
            let oldest = self.parked.remove(0);
            self.destroy(oldest.instance);
        }
    }

    fn destroy(&mut self, instance: Instance) {
        let _scope = self.crash_site.plugin_scope(&instance.plugin.id);
        info!("plugin released: '{}'", instance.plugin.name);
        drop(instance);
        self.modules
            .retain(|_, module| Rc::strong_count(module) > 1);
    }

    /// Parks instances whose audio node is gone.
    fn finish_unloads(&mut self) {
        let ready: Vec<String> = self
            .unloading
            .iter()
            .filter(|id| self.instances.get(*id).is_none_or(|i| !i.in_use()))
            .cloned()
            .collect();
        for id in ready {
            self.unloading.retain(|other| *other != id);
            let _scope = self.crash_site.plugin_scope(&id);
            if editor::close(&id) {
                self.emit(event_editor(&id, false, false));
            }
            if let Some(instance) = self.instances.remove(&id) {
                if let Some(code) = instance.faulted() {
                    // Tearing it down would call into the crashed plugin.
                    // Keep its memory and module instead.
                    warn!(
                        "plugin '{}' crashed ({}); leaving its instance loaded but unused",
                        instance.plugin.name,
                        crash::describe_exception(code)
                    );
                    std::mem::forget(instance);
                } else {
                    self.park(instance);
                }
            }
        }
    }

    fn release_all(&mut self) {
        for id in editor::open_ids() {
            editor::close(&id);
        }
        for (id, instance) in self.instances.drain() {
            let _scope = self.crash_site.plugin_scope(&id);
            if instance.faulted().is_some() {
                std::mem::forget(instance);
            } else if instance.in_use() {
                // The audio path should have stopped first. Never tear down a
                // processor the audio thread may still call; leak it instead.
                warn!(
                    "plugin '{}' still in use at shutdown; leaving it loaded",
                    instance.plugin.name
                );
                std::mem::forget(instance);
            }
        }
        for parked in self.parked.drain(..) {
            let _scope = self.crash_site.plugin_scope(&parked.instance.plugin.id);
            drop(parked.instance);
        }
        // A leaked instance keeps its own module reference, so its code stays loaded.
        self.modules.clear();
    }
    fn tick(&mut self) {
        self.report_closed_editors();
        if !self.unloading.is_empty() {
            self.finish_unloads();
        }
        self.release_expired();
        for (id, instance) in &self.instances {
            if instance.faulted().is_some() {
                continue;
            }
            let _scope = self.crash_site.plugin_scope(id);
            let edited: Vec<(u32, f64)> = instance.handler.edited.borrow_mut().drain().collect();
            let flags = instance.handler.restart_flags.replace(0);
            if !edited.is_empty() {
                let values: Vec<_> = edited
                    .iter()
                    .map(|&(parameter, value)| {
                        json!({
                            "paramId": parameter,
                            "value": value,
                            "text": instance.text_for(parameter, value),
                        })
                    })
                    .collect();
                let line = Outgoing::event(
                    crate::protocol::event::PLUGIN_PARAMETERS,
                    json!({ "id": id, "values": values }),
                )
                .to_line();
                let _ = self.events.send(line.into());
            }
            if flags & (RestartFlags_::kParamValuesChanged | RestartFlags_::kParamTitlesChanged)
                != 0
            {
                let line = Outgoing::event(
                    crate::protocol::event::PLUGIN_PARAMETERS,
                    json!({ "id": id, "reset": true }),
                )
                .to_line();
                let _ = self.events.send(line.into());
            }
            if flags & RestartFlags_::kLatencyChanged != 0
                && let Some((old, new)) = instance.reread_latency()
            {
                // The audio service sees the new value on its next meter tick.
                info!(
                    "plugin '{}' latency changed from {old} to {new} samples",
                    instance.plugin.name
                );
            }
        }
    }

    fn report_closed_editors(&mut self) {
        for id in editor::take_closed() {
            self.emit(event_editor(&id, false, false));
        }
        for (id, width, height) in editor::take_resized() {
            let line = Outgoing::event(
                crate::protocol::event::PLUGIN_EDITOR_SIZE,
                json!({ "id": id, "width": width, "height": height }),
            )
            .to_line();
            self.emit(line);
        }
    }

    fn emit(&self, line: String) {
        let _ = self.events.send(line.into());
    }
}

fn event_editor(id: &str, open: bool, embedded: bool) -> String {
    Outgoing::event(
        crate::protocol::event::PLUGIN_EDITOR,
        json!({ "id": id, "open": open, "embedded": embedded }),
    )
    .to_line()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_plugin_that_hangs_holds_nothing_up_and_is_waited_for() {
        let (events, _) = broadcast::channel(8);
        let limits = Limits {
            load: Duration::from_millis(100),
            other: Duration::from_millis(100),
        };
        let host = PluginHost::start_limited(events, CrashSite::in_memory(), limits).unwrap();
        assert!(host.close_editor("a").await.is_ok());
        let (release, until) = mpsc::channel();
        host.send(Request::Hang(until)).unwrap();

        assert_eq!(host.close_editor("a").await.unwrap_err(), STALLED);
        assert!(host.stalled());
        // From now on nothing waits.
        let began = Instant::now();
        assert!(host.states().await.is_empty());
        assert_eq!(host.node_blocking("a", 48_000).err().unwrap(), STALLED);
        assert!(!host.shutdown().await);
        assert!(began.elapsed() < Duration::from_millis(100));

        // The watcher notices too, for editors inside the app's window.
        let wait_for = async |hung: bool| {
            for _ in 0..600 {
                if host.is_hung() == hung && host.stalled() == hung {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        };
        assert!(wait_for(true).await);
        release.send(()).unwrap();
        assert!(wait_for(false).await);
        assert!(host.close_editor("a").await.is_ok());
        assert!(host.shutdown().await);
    }
}
