//! Notification-area icon. The engine keeps processing the microphone after
//! the app window is closed, so it needs a visible presence of its own: a
//! status tooltip and a menu that controls audio without opening the app.
//!
//! The icon lives on its own thread with a hidden window and a message loop.
//! The menu is a native Windows 11 menu: rounded, in the system's light or
//! dark mode, rendered for the display it opens on, with Segoe Fluent icons.
//! What it shows comes from [`TrayStatus`], which the engine keeps current;
//! what the user picks comes back as a [`TrayEvent`].

use std::cell::RefCell;
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::COLORREF;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, GdiFlush, HBITMAP,
    HGDIOBJ, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, OUT_DEFAULT_PRECIS, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    HICON, HMENU, IDI_APPLICATION, InsertMenuItemW, LR_DEFAULTCOLOR, LoadIconW, MENUINFO,
    MENUITEMINFOW, MFS_CHECKED, MFS_DEFAULT, MFS_DISABLED, MFS_ENABLED, MFT_RADIOCHECK,
    MFT_SEPARATOR, MFT_STRING, MIIM_BITMAP, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING,
    MIIM_SUBMENU, MIM_STYLE, MNS_CHECKORBMP, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, SetMenuInfo,
    TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{PCSTR, PWSTR, w};

mod flyout;

const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon-32.png");
const ICON_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
/// Posted by [`TrayNotifier::status_changed`]: refresh the tooltip.
const WM_TRAY_STATUS: u32 = WM_APP + 2;
/// Posted by the flyout when it loses focus: close it outside its own messages.
const WM_TRAY_CLOSE_FLYOUT: u32 = WM_APP + 3;

/// Windows ends a process that takes more than 5 s to answer.
const END_SESSION_WAIT: Duration = Duration::from_millis(4500);

static STOPPED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Audio has stopped and everything is saved, so Windows may end the engine.
/// Call it before dropping the [`Tray`].
pub fn engine_stopped() {
    *STOPPED.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    STOPPED.1.notify_all();
}

/// Windows is shutting down or signing out, or an installer is replacing yap:
/// stop as Exit does. Ending the process under loaded plugins would look like
/// a crash at the next start, and plugins would come up paused.
fn end_session() {
    emit(TrayEvent::Exit);
    let stopped = STOPPED.0.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = STOPPED
        .1
        .wait_timeout_while(stopped, END_SESSION_WAIT, |stopped| !*stopped);
}

/// A recording or playback endpoint the menu can switch to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayDevice {
    pub id: String,
    pub name: String,
}

/// What the audio path is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TrayAudio {
    /// Not known yet (the engine is still starting).
    #[default]
    Unknown,
    Stopped,
    Running,
    /// Enabled but waiting for a device; the text says why.
    Recovering(String),
}

/// Everything the menu and tooltip show. The engine updates it whenever the
/// audio state, the devices or the presets change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayStatus {
    pub audio: TrayAudio,
    pub headphones: TrayAudio,
    pub headphone_route_chosen: bool,
    pub muted: bool,
    pub monitor: bool,
    pub bypassed: bool,
    pub effects: usize,
    /// Chosen endpoints; `None` follows the Windows default.
    pub input: Option<String>,
    pub output: Option<String>,
    /// Names of the endpoints actually open, when running.
    pub input_name: Option<String>,
    pub output_name: Option<String>,
    pub inputs: Vec<TrayDevice>,
    pub outputs: Vec<TrayDevice>,
    pub presets: Vec<String>,
}

/// What the user picked in the tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    /// Show the app window.
    Open,
    /// Stop audio and quit the engine.
    Exit,
    /// Start (`true`) or stop the audio path.
    SetEnabled(bool),
    SetHeadphones(bool),
    SetMuted(bool),
    SetMonitor(bool),
    SetBypassed(bool),
    /// Choose a recording device; `None` follows the Windows default.
    SetInput(Option<String>),
    /// Choose a playback device; `None` follows the Windows default.
    SetOutput(Option<String>),
    LoadPreset(String),
}

// ---- Menu model (pure, testable) -------------------------------------------

/// Segoe Fluent Icons code points used in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Open = 0xE8A7,
    Play = 0xE768,
    Stop = 0xE71A,
    Microphone = 0xE720,
    Speaker = 0xE7F5,
    Library = 0xE8F1,
    Exit = 0xE7E8,
    Mute = 0xE74F,
    Headphones = 0xE7F6,
    Equalizer = 0xE9E9,
    Check = 0xE73E,
    Back = 0xE76B,
    Chevron = 0xE76C,
}

/// How the status reads at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Audio is running.
    Good,
    /// Audio should run but cannot right now, or the output is muted.
    Attention,
    /// Audio is off or not known yet.
    Quiet,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MenuEntry {
    /// What yap is doing, and the route when it is running.
    Header {
        status: String,
        tone: Tone,
        input: Option<String>,
        output: Option<String>,
    },
    /// Greyed text that only informs.
    Note(String),
    Separator,
    Item {
        text: String,
        glyph: Option<Glyph>,
        /// A switch (`switch`), a check mark beside a choice (`radio`), or nothing.
        checked: bool,
        radio: bool,
        switch: bool,
        enabled: bool,
        /// Bold; what clicking the icon itself does.
        default: bool,
        event: TrayEvent,
    },
    /// Leads to a page (or submenu) of choices; `detail` names the current one.
    Submenu {
        text: String,
        glyph: Option<Glyph>,
        detail: Option<String>,
        entries: Vec<MenuEntry>,
    },
}

fn item(text: impl Into<String>, glyph: Option<Glyph>, event: TrayEvent) -> MenuEntry {
    action(text, glyph, true, false, event)
}

fn action(
    text: impl Into<String>,
    glyph: Option<Glyph>,
    enabled: bool,
    default: bool,
    event: TrayEvent,
) -> MenuEntry {
    MenuEntry::Item {
        text: text.into(),
        glyph,
        checked: false,
        radio: false,
        switch: false,
        enabled,
        default,
        event,
    }
}

fn toggle(
    text: impl Into<String>,
    glyph: Glyph,
    on: bool,
    enabled: bool,
    event: TrayEvent,
) -> MenuEntry {
    MenuEntry::Item {
        text: text.into(),
        glyph: Some(glyph),
        checked: on,
        radio: false,
        switch: true,
        enabled,
        default: false,
        event,
    }
}

fn choice(text: impl Into<String>, checked: bool, event: TrayEvent) -> MenuEntry {
    MenuEntry::Item {
        text: text.into(),
        glyph: None,
        checked,
        radio: true,
        switch: false,
        enabled: true,
        default: false,
        event,
    }
}

/// One line saying what yap is doing, for the menu and the tooltip.
pub fn status_line(status: &TrayStatus) -> String {
    match &status.audio {
        TrayAudio::Unknown => "Starting…".into(),
        TrayAudio::Stopped if status.headphones == TrayAudio::Running => {
            "Headphones running".into()
        }
        TrayAudio::Stopped if matches!(status.headphones, TrayAudio::Recovering(_)) => {
            "Waiting for headphone routing".into()
        }
        TrayAudio::Stopped => "Audio is off".into(),
        TrayAudio::Recovering(why) => {
            let why = why.trim();
            if why.is_empty() {
                "Waiting for an audio device".into()
            } else {
                format!("Waiting: {}", shorten(why, 60))
            }
        }
        TrayAudio::Running if status.muted => "Running · output muted".into(),
        TrayAudio::Running if status.bypassed => "Running · effects bypassed".into(),
        TrayAudio::Running => "Running".into(),
    }
}

fn tone(status: &TrayStatus) -> Tone {
    match status.audio {
        TrayAudio::Running if status.muted => Tone::Attention,
        TrayAudio::Running => Tone::Good,
        TrayAudio::Recovering(_) => Tone::Attention,
        TrayAudio::Stopped if status.headphones == TrayAudio::Running => Tone::Good,
        TrayAudio::Stopped if matches!(status.headphones, TrayAudio::Recovering(_)) => {
            Tone::Attention
        }
        TrayAudio::Stopped | TrayAudio::Unknown => Tone::Quiet,
    }
}

/// The tooltip over the icon (at most 127 characters).
pub fn tooltip(status: &TrayStatus) -> String {
    let mut text = format!("yap · {}", status_line(status));
    if status.audio == TrayAudio::Running
        && let (Some(input), Some(output)) = (&status.input_name, &status.output_name)
    {
        text.push_str(&format!(
            "\n{} → {}",
            shorten(input, 40),
            shorten(output, 40)
        ));
    }
    shorten(&text, 127)
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }
}

fn devices(
    chosen: &Option<String>,
    list: &[TrayDevice],
    event: fn(Option<String>) -> TrayEvent,
) -> Vec<MenuEntry> {
    let mut entries = vec![choice("Windows default", chosen.is_none(), event(None))];
    if !list.is_empty() {
        entries.push(MenuEntry::Separator);
    }
    for device in list {
        entries.push(choice(
            shorten(&device.name, 64),
            chosen.as_deref() == Some(device.id.as_str()),
            event(Some(device.id.clone())),
        ));
    }
    entries
}

/// The chosen device's name, or "Windows default".
fn chosen_name(chosen: &Option<String>, list: &[TrayDevice]) -> String {
    match chosen {
        None => "Windows default".into(),
        Some(id) => list
            .iter()
            .find(|device| &device.id == id)
            .map_or_else(|| "Not connected".into(), |device| device.name.clone()),
    }
}

/// The whole menu for the given status, top to bottom.
pub fn menu(status: &TrayStatus) -> Vec<MenuEntry> {
    let known = status.audio != TrayAudio::Unknown;
    let enabled = matches!(status.audio, TrayAudio::Running | TrayAudio::Recovering(_));
    let running = status.audio == TrayAudio::Running;
    let mut entries = vec![
        MenuEntry::Header {
            status: status_line(status),
            tone: tone(status),
            input: status.input_name.clone().filter(|_| running),
            output: status.output_name.clone().filter(|_| running),
        },
        MenuEntry::Separator,
        action("Open yap", Some(Glyph::Open), true, true, TrayEvent::Open),
        MenuEntry::Separator,
        toggle(
            "Mute output",
            Glyph::Mute,
            status.muted,
            known,
            TrayEvent::SetMuted(!status.muted),
        ),
        toggle(
            "Monitor",
            Glyph::Headphones,
            status.monitor,
            known,
            TrayEvent::SetMonitor(!status.monitor),
        ),
    ];
    let headphones_on = matches!(
        status.headphones,
        TrayAudio::Running | TrayAudio::Recovering(_)
    );
    if status.headphone_route_chosen || headphones_on {
        entries.push(toggle(
            "Headphone EQ",
            Glyph::Headphones,
            headphones_on,
            known,
            TrayEvent::SetHeadphones(!headphones_on),
        ));
    }
    let bypass = match status.effects {
        0 => "Bypass effects".to_owned(),
        1 => "Bypass effects (1)".to_owned(),
        n => format!("Bypass effects ({n})"),
    };
    entries.push(toggle(
        bypass,
        Glyph::Equalizer,
        status.bypassed,
        known,
        TrayEvent::SetBypassed(!status.bypassed),
    ));
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Submenu {
        text: "Input".into(),
        glyph: Some(Glyph::Microphone),
        detail: Some(chosen_name(&status.input, &status.inputs)),
        entries: devices(&status.input, &status.inputs, TrayEvent::SetInput),
    });
    entries.push(MenuEntry::Submenu {
        text: "Output".into(),
        glyph: Some(Glyph::Speaker),
        detail: Some(chosen_name(&status.output, &status.outputs)),
        entries: devices(&status.output, &status.outputs, TrayEvent::SetOutput),
    });
    entries.push(MenuEntry::Submenu {
        text: "Preset".into(),
        glyph: Some(Glyph::Library),
        detail: None,
        entries: if status.presets.is_empty() {
            vec![MenuEntry::Note("No saved presets".into())]
        } else {
            status
                .presets
                .iter()
                .map(|name| item(shorten(name, 64), None, TrayEvent::LoadPreset(name.clone())))
                .collect()
        },
    });
    entries.push(MenuEntry::Separator);
    entries.push(if enabled {
        action(
            "Stop audio",
            Some(Glyph::Stop),
            known,
            false,
            TrayEvent::SetEnabled(false),
        )
    } else {
        action(
            "Start audio",
            Some(Glyph::Play),
            known,
            false,
            TrayEvent::SetEnabled(true),
        )
    });
    entries.push(item(
        "Stop audio and exit",
        Some(Glyph::Exit),
        TrayEvent::Exit,
    ));
    entries
}

/// What a switch shows right after it is flipped, before the engine reports back.
pub fn anticipate(status: &mut TrayStatus, event: &TrayEvent) {
    match event {
        TrayEvent::SetMuted(on) => status.muted = *on,
        TrayEvent::SetMonitor(on) => status.monitor = *on,
        TrayEvent::SetBypassed(on) => status.bypassed = *on,
        _ => {}
    }
}

// ---- Native icon and menu ---------------------------------------------------

type TrayHandler = Box<dyn Fn(TrayEvent)>;

thread_local! {
    static HANDLER: RefCell<Option<TrayHandler>> = const { RefCell::new(None) };
    static STATUS: RefCell<Option<Arc<Mutex<TrayStatus>>>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: RefCell<u32> = const { RefCell::new(0) };
    static ICON: RefCell<HICON> = const { RefCell::new(HICON(std::ptr::null_mut())) };
}

/// The icon is removed when this is dropped.
pub struct Tray {
    window: isize,
    thread: Option<JoinHandle<()>>,
}

/// Tells the tray thread that [`TrayStatus`] changed. Cheap to copy and send.
#[derive(Debug, Clone, Copy)]
pub struct TrayNotifier {
    window: isize,
}

impl TrayNotifier {
    pub fn status_changed(&self) {
        // SAFETY: posts to a window owned by the tray thread; harmless if it is gone.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.window as *mut _)),
                WM_TRAY_STATUS,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

impl Tray {
    /// Shows the icon. `on_event` runs on the tray thread and must not block.
    /// Returns `None` when the icon cannot be shown, for example in a session
    /// with no desktop shell; the engine works without it.
    pub fn show(
        status: Arc<Mutex<TrayStatus>>,
        on_event: impl Fn(TrayEvent) + Send + 'static,
    ) -> Option<Self> {
        let (ready_tx, ready_rx) = mpsc::channel::<Option<isize>>();
        let thread = thread::Builder::new()
            .name("yap-tray".into())
            .spawn(move || tray_thread(status, Box::new(on_event), ready_tx))
            .ok()?;
        match ready_rx.recv() {
            Ok(Some(window)) => Some(Self {
                window,
                thread: Some(thread),
            }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }

    pub fn notifier(&self) -> TrayNotifier {
        TrayNotifier {
            window: self.window,
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: posts to a window owned by the tray thread; harmless if it is gone.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.window as *mut _)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn tray_thread(
    status: Arc<Mutex<TrayStatus>>,
    on_event: Box<dyn Fn(TrayEvent)>,
    ready: mpsc::Sender<Option<isize>>,
) {
    HANDLER.with(|handler| *handler.borrow_mut() = Some(on_event));
    STATUS.with(|slot| *slot.borrow_mut() = Some(status));

    // SAFETY: ordinary Win32 window setup and message loop, all on this thread.
    unsafe {
        // Only this thread: plugin editors choose their own DPI handling.
        // Without it Windows stretches the menu's bitmap on scaled displays.
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        dark_mode::allow_for_app();

        let class_name = w!("YapEngineTray");
        let Ok(module) = GetModuleHandleW(None) else {
            let _ = ready.send(None);
            return;
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&class);
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("yap audio engine"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            let _ = ready.send(None);
            return;
        };
        dark_mode::allow_for_window(window);

        // Explorer broadcasts this when it restarts and has lost every icon.
        TASKBAR_CREATED
            .with(|message| *message.borrow_mut() = RegisterWindowMessageW(w!("TaskbarCreated")));
        ICON.with(|icon| *icon.borrow_mut() = load_icon());

        if !add_icon(window) {
            let _ = DestroyWindow(window);
            let _ = ready.send(None);
            return;
        }
        let _ = ready.send(Some(window.0 as isize));

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        ICON.with(|icon| {
            let _ = DestroyIcon(*icon.borrow());
        });
    }
    HANDLER.with(|handler| *handler.borrow_mut() = None);
    STATUS.with(|slot| *slot.borrow_mut() = None);
}

fn current_status() -> TrayStatus {
    STATUS.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|status| status.lock().ok().map(|status| status.clone()))
            .unwrap_or_default()
    })
}

fn load_icon() -> HICON {
    // SAFETY: the PNG is a valid icon resource image; on failure fall back to
    // the stock application icon, which always exists.
    unsafe {
        CreateIconFromResourceEx(
            ICON_PNG,
            true,
            0x0003_0000,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default()
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: ICON.with(|icon| *icon.borrow()),
        ..Default::default()
    };
    let tip = tooltip(&current_status());
    for (slot, unit) in data.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *slot = unit;
    }
    data
}

fn add_icon(window: HWND) -> bool {
    // SAFETY: `icon_data` is fully initialized for NIM_ADD.
    unsafe { Shell_NotifyIconW(NIM_ADD, &icon_data(window)).as_bool() }
}

fn emit(event: TrayEvent) {
    HANDLER.with(|handler| {
        if let Some(handler) = handler.borrow().as_ref() {
            handler(event);
        }
    });
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TRAY => {
            // Without NOTIFYICON_VERSION_4 the mouse message arrives in lParam.
            match lparam.0 as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => emit(TrayEvent::Open),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(window),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY_STATUS => {
            // SAFETY: modifies the icon this window added.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &icon_data(window));
            }
            flyout::status_changed();
            LRESULT(0)
        }
        // `wparam` is false when another program cancelled the shutdown.
        WM_ENDSESSION if wparam.0 != 0 => {
            end_session();
            LRESULT(0)
        }
        WM_TRAY_CLOSE_FLYOUT => {
            flyout::close();
            LRESULT(0)
        }
        WM_DESTROY => {
            flyout::close();
            // SAFETY: removes the icon this window added, then ends the loop.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ if message != 0 && message == TASKBAR_CREATED.with(|m| *m.borrow()) => {
            add_icon(window);
            LRESULT(0)
        }
        // SAFETY: default handling for everything else, including WM_CLOSE,
        // which destroys the window.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Native menu built from the model; owns the glyph bitmaps until it closes.
struct NativeMenu {
    root: HMENU,
    bitmaps: Vec<HBITMAP>,
    events: Vec<TrayEvent>,
    glyphs: GlyphPainter,
}

impl NativeMenu {
    /// Command IDs start at 1; 0 means "nothing chosen".
    fn build(&mut self, menu: HMENU, entries: &[MenuEntry]) {
        // SAFETY: `menu` is a live popup menu; every string outlives its insert call.
        unsafe {
            let info = MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_STYLE,
                // One column for both check marks and icons, like Explorer.
                dwStyle: MNS_CHECKORBMP,
                ..Default::default()
            };
            let _ = SetMenuInfo(menu, &info);
            for (position, entry) in entries.iter().enumerate() {
                let mut text: Vec<u16>;
                let mut info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    ..Default::default()
                };
                match entry {
                    MenuEntry::Separator => {
                        info.fMask = MIIM_FTYPE;
                        info.fType = MFT_SEPARATOR;
                    }
                    MenuEntry::Header { .. } => continue,
                    MenuEntry::Note(note) => {
                        text = wide(note);
                        info.fMask = MIIM_FTYPE | MIIM_STRING | MIIM_STATE;
                        info.fType = MFT_STRING;
                        info.fState = MFS_DISABLED;
                        info.dwTypeData = PWSTR(text.as_mut_ptr());
                    }
                    MenuEntry::Item {
                        text: label,
                        glyph,
                        checked,
                        radio,
                        enabled,
                        default,
                        event,
                        ..
                    } => {
                        text = wide(label);
                        self.events.push(event.clone());
                        info.fMask = MIIM_FTYPE | MIIM_STRING | MIIM_STATE | MIIM_ID;
                        info.fType = if *radio {
                            MFT_STRING | MFT_RADIOCHECK
                        } else {
                            MFT_STRING
                        };
                        let mut state = if *enabled { MFS_ENABLED } else { MFS_DISABLED };
                        if *checked {
                            state |= MFS_CHECKED;
                        }
                        if *default {
                            state |= MFS_DEFAULT;
                        }
                        info.fState = state;
                        info.wID = self.events.len() as u32;
                        info.dwTypeData = PWSTR(text.as_mut_ptr());
                        if let Some(bitmap) = glyph.and_then(|glyph| self.glyphs.paint(glyph)) {
                            self.bitmaps.push(bitmap);
                            info.fMask |= MIIM_BITMAP;
                            info.hbmpItem = bitmap;
                        }
                    }
                    MenuEntry::Submenu {
                        text: label,
                        glyph,
                        entries,
                        ..
                    } => {
                        let Ok(submenu) = CreatePopupMenu() else {
                            continue;
                        };
                        self.build(submenu, entries);
                        text = wide(label);
                        info.fMask = MIIM_FTYPE | MIIM_STRING | MIIM_SUBMENU;
                        info.fType = MFT_STRING;
                        info.hSubMenu = submenu;
                        info.dwTypeData = PWSTR(text.as_mut_ptr());
                        if let Some(bitmap) = glyph.and_then(|glyph| self.glyphs.paint(glyph)) {
                            self.bitmaps.push(bitmap);
                            info.fMask |= MIIM_BITMAP;
                            info.hbmpItem = bitmap;
                        }
                    }
                }
                let _ = InsertMenuItemW(menu, position as u32, true, &info);
            }
        }
    }
}

impl Drop for NativeMenu {
    fn drop(&mut self) {
        // SAFETY: destroys the menu tree (submenus included) and the bitmaps it used.
        unsafe {
            let _ = DestroyMenu(self.root);
            for bitmap in self.bitmaps.drain(..) {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The native menu has no header row: the header becomes greyed lines,
/// kept short because a native menu is as wide as its longest line.
fn native_entries(entries: Vec<MenuEntry>) -> Vec<MenuEntry> {
    entries
        .into_iter()
        .flat_map(|entry| match entry {
            MenuEntry::Header {
                status,
                input,
                output,
                ..
            } => {
                let mut notes = vec![MenuEntry::Note(format!("yap · {status}"))];
                if let (Some(input), Some(output)) = (input, output) {
                    notes.push(MenuEntry::Note(format!(
                        "{} → {}",
                        shorten(&input, 24),
                        shorten(&output, 24)
                    )));
                }
                notes
            }
            other => vec![other],
        })
        .collect()
}

/// Opens the tray flyout, or the native menu when assistive technology is on
/// (the flyout is custom drawn and not exposed to screen readers) or the
/// flyout cannot be created.
fn show_menu(window: HWND) {
    if !flyout::prefer_native() && flyout::show(window) {
        return;
    }
    show_native_menu(window);
}

fn show_native_menu(window: HWND) {
    let entries = native_entries(menu(&current_status()));
    // SAFETY: standard popup-menu sequence on the window's own thread.
    unsafe {
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        dark_mode::refresh_menus();

        let Ok(root) = CreatePopupMenu() else { return };
        let mut native = NativeMenu {
            root,
            bitmaps: Vec::new(),
            events: Vec::new(),
            glyphs: GlyphPainter {
                dpi: dpi_y.max(96),
                dark: dark_mode::system_is_dark(),
            },
        };
        native.build(root, &entries);

        // Required so the menu closes when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let choice = TrackPopupMenu(
            root,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            cursor.x,
            cursor.y,
            None,
            window,
            None,
        );
        // Documented workaround so a second right-click opens the menu again.
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));

        let chosen = (choice.0 as usize)
            .checked_sub(1)
            .and_then(|index| native.events.get(index).cloned());
        drop(native);
        if let Some(event) = chosen {
            emit(event);
        }
    }
}

/// Renders Segoe Fluent Icons glyphs into premultiplied 32-bit bitmaps in the
/// menu's text colour, at the menu's DPI.
struct GlyphPainter {
    dpi: u32,
    dark: bool,
}

impl GlyphPainter {
    fn paint(&self, glyph: Glyph) -> Option<HBITMAP> {
        let size = (16 * self.dpi).div_ceil(96) as i32;
        // SAFETY: a private DIB section and memory DC, released before returning.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let info = BITMAPINFO {
                bmiHeader: header,
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old_bitmap = SelectObject(dc, HGDIOBJ(bitmap.0));
            let font = CreateFontW(
                -(size * 15 / 16),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe Fluent Icons"),
            );
            let old_font = SelectObject(dc, HGDIOBJ(font.0));
            let _ = SetBkMode(dc, TRANSPARENT);
            let _ = SetTextColor(dc, COLORREF(0x00FF_FFFF));
            let mut text = [glyph as u16];
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: size,
                bottom: size,
            };
            let _ = DrawTextW(
                dc,
                &mut text,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = GdiFlush();

            // White-on-black coverage becomes alpha; colour it like menu text.
            let (r, g, b) = if self.dark {
                (0xFF, 0xFF, 0xFF)
            } else {
                (0x1B, 0x1B, 0x1B)
            };
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (size * size) as usize);
            for pixel in pixels.iter_mut() {
                let [blue, green, red, _] = pixel.to_le_bytes();
                let alpha = u32::from(red.max(green).max(blue));
                let premultiply = |channel: u32| channel * alpha / 255;
                *pixel =
                    (alpha << 24) | (premultiply(r) << 16) | (premultiply(g) << 8) | premultiply(b);
            }

            SelectObject(dc, old_font);
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = DeleteDC(dc);
            Some(bitmap)
        }
    }
}

/// Lets the menu follow the Windows light or dark app mode, as Explorer's
/// do. The functions are uxtheme.dll exports by ordinal, present on every
/// Windows 11 build; when one is missing the menu stays light.
mod dark_mode {
    use super::*;

    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type AllowDarkModeForWindow = unsafe extern "system" fn(HWND, bool) -> bool;
    type FlushMenuThemes = unsafe extern "system" fn();

    fn export(ordinal: usize) -> Option<unsafe extern "system" fn() -> isize> {
        // SAFETY: uxtheme is a system DLL; an ordinal is passed as a pointer-sized integer.
        unsafe {
            let module = LoadLibraryW(w!("uxtheme.dll")).ok()?;
            GetProcAddress(module, PCSTR(ordinal as *const u8))
        }
    }

    pub fn allow_for_app() {
        if let Some(function) = export(135) {
            // SAFETY: ordinal 135 is SetPreferredAppMode(PreferredAppMode); 1 = AllowDark.
            unsafe {
                let set: SetPreferredAppMode = std::mem::transmute(function);
                set(1);
            }
        }
    }

    pub fn allow_for_window(window: HWND) {
        if let Some(function) = export(133) {
            // SAFETY: ordinal 133 is AllowDarkModeForWindow(HWND, BOOL).
            unsafe {
                let allow: AllowDarkModeForWindow = std::mem::transmute(function);
                allow(window, true);
            }
        }
    }

    /// Picks up a light/dark switch made since the last menu.
    pub fn refresh_menus() {
        if let Some(function) = export(136) {
            // SAFETY: ordinal 136 is FlushMenuThemes().
            unsafe {
                let flush: FlushMenuThemes = std::mem::transmute(function);
                flush();
            }
        }
    }

    /// Whether apps use the dark theme (Settings › Personalization › Colors).
    pub fn system_is_dark() -> bool {
        let mut value = 1u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: reads one DWORD into `value`.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
        };
        result.is_ok() && value == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running() -> TrayStatus {
        TrayStatus {
            audio: TrayAudio::Running,
            effects: 3,
            input: Some("mic".into()),
            input_name: Some("Analogue 1 + 2 (Focusrite USB Audio)".into()),
            output_name: Some("Speakers (Steam Streaming Microphone)".into()),
            inputs: vec![
                TrayDevice {
                    id: "mic".into(),
                    name: "Focusrite".into(),
                },
                TrayDevice {
                    id: "cam".into(),
                    name: "Webcam".into(),
                },
            ],
            outputs: vec![TrayDevice {
                id: "cable".into(),
                name: "Steam cable".into(),
            }],
            presets: vec!["voice".into()],
            ..TrayStatus::default()
        }
    }

    fn find<'a>(entries: &'a [MenuEntry], label: &str) -> &'a MenuEntry {
        entries
            .iter()
            .find(|entry| match entry {
                MenuEntry::Item { text, .. } | MenuEntry::Submenu { text, .. } => text == label,
                _ => false,
            })
            .unwrap_or_else(|| panic!("no '{label}' in {entries:?}"))
    }

    #[test]
    fn running_audio_offers_stop_and_shows_the_route() {
        let entries = menu(&running());
        assert!(matches!(
            &entries[0],
            MenuEntry::Header { status, tone: Tone::Good, input: Some(input), output: Some(_) }
                if status == "Running" && input.contains("Focusrite")
        ));
        assert!(matches!(
            find(&entries, "Stop audio"),
            MenuEntry::Item {
                event: TrayEvent::SetEnabled(false),
                ..
            }
        ));
        assert!(matches!(
            find(&entries, "Open yap"),
            MenuEntry::Item {
                default: true,
                event: TrayEvent::Open,
                ..
            }
        ));
    }

    #[test]
    fn switches_show_state_and_pages_name_the_current_choice() {
        let entries = menu(&TrayStatus {
            monitor: true,
            ..running()
        });
        assert!(matches!(
            find(&entries, "Monitor"),
            MenuEntry::Item {
                switch: true,
                checked: true,
                event: TrayEvent::SetMonitor(false),
                ..
            }
        ));
        assert!(
            matches!(find(&entries, "Input"), MenuEntry::Submenu { detail: Some(name), .. } if name == "Focusrite")
        );
        assert!(
            matches!(find(&entries, "Output"), MenuEntry::Submenu { detail: Some(name), .. } if name == "Windows default")
        );
    }

    #[test]
    fn a_flipped_switch_shows_its_new_state_before_the_engine_answers() {
        let mut status = running();
        anticipate(&mut status, &TrayEvent::SetMuted(true));
        anticipate(&mut status, &TrayEvent::SetBypassed(true));
        assert!(status.muted && status.bypassed);
        assert_eq!(tone(&status), Tone::Attention);
    }

    #[test]
    fn the_native_menu_keeps_the_route_short() {
        let long = TrayStatus {
            input_name: Some("Analogue 1 + 2 (3- Focusrite USB Audio)".into()),
            output_name: Some("Speakers (Steam Streaming Microphone)".into()),
            ..running()
        };
        let entries = native_entries(menu(&long));
        let notes: Vec<_> = entries
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Note(text) => Some(text.chars().count()),
                _ => None,
            })
            .collect();
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().all(|&length| length <= 52), "{notes:?}");
    }

    #[test]
    fn stopped_audio_offers_start() {
        let status = TrayStatus {
            audio: TrayAudio::Stopped,
            ..running()
        };
        let entries = menu(&status);
        assert!(matches!(
            find(&entries, "Start audio"),
            MenuEntry::Item {
                event: TrayEvent::SetEnabled(true),
                enabled: true,
                ..
            }
        ));
        assert_eq!(status_line(&status), "Audio is off");
    }

    #[test]
    fn toggles_show_their_state_and_flip_it() {
        let status = TrayStatus {
            muted: true,
            bypassed: false,
            ..running()
        };
        let entries = menu(&status);
        assert!(matches!(
            find(&entries, "Mute output"),
            MenuEntry::Item {
                checked: true,
                event: TrayEvent::SetMuted(false),
                ..
            }
        ));
        assert!(matches!(
            find(&entries, "Bypass effects (3)"),
            MenuEntry::Item {
                checked: false,
                event: TrayEvent::SetBypassed(true),
                ..
            }
        ));
        assert_eq!(status_line(&status), "Running · output muted");
    }

    #[test]
    fn device_submenus_mark_the_chosen_device() {
        let entries = menu(&running());
        let MenuEntry::Submenu {
            entries: inputs, ..
        } = find(&entries, "Input")
        else {
            panic!()
        };
        assert!(matches!(
            find(inputs, "Windows default"),
            MenuEntry::Item {
                checked: false,
                radio: true,
                ..
            }
        ));
        assert!(matches!(
            find(inputs, "Focusrite"),
            MenuEntry::Item { checked: true, .. }
        ));
        assert!(
            matches!(find(inputs, "Webcam"), MenuEntry::Item { event: TrayEvent::SetInput(Some(id)), .. } if id == "cam")
        );
        let MenuEntry::Submenu {
            entries: outputs, ..
        } = find(&entries, "Output")
        else {
            panic!()
        };
        assert!(matches!(
            find(outputs, "Windows default"),
            MenuEntry::Item {
                checked: true,
                event: TrayEvent::SetOutput(None),
                ..
            }
        ));
    }

    #[test]
    fn presets_load_by_name_and_an_empty_list_says_so() {
        let entries = menu(&running());
        let MenuEntry::Submenu {
            entries: presets, ..
        } = find(&entries, "Preset")
        else {
            panic!()
        };
        assert!(
            matches!(find(presets, "voice"), MenuEntry::Item { event: TrayEvent::LoadPreset(name), .. } if name == "voice")
        );
        let empty = menu(&TrayStatus {
            presets: vec![],
            ..running()
        });
        let MenuEntry::Submenu {
            entries: presets, ..
        } = find(&empty, "Preset")
        else {
            panic!()
        };
        assert_eq!(presets, &vec![MenuEntry::Note("No saved presets".into())]);
    }

    #[test]
    fn controls_wait_until_the_engine_knows_the_state() {
        let entries = menu(&TrayStatus::default());
        assert!(matches!(
            find(&entries, "Mute output"),
            MenuEntry::Item { enabled: false, .. }
        ));
        assert!(matches!(
            find(&entries, "Start audio"),
            MenuEntry::Item { enabled: false, .. }
        ));
        assert!(matches!(
            find(&entries, "Stop audio and exit"),
            MenuEntry::Item { enabled: true, .. }
        ));
    }

    #[test]
    fn tooltip_names_the_route_and_fits_the_shell_limit() {
        let tip = tooltip(&running());
        assert!(tip.starts_with("yap · Running\n"));
        assert!(tip.chars().count() <= 127);
        let waiting = TrayStatus {
            audio: TrayAudio::Recovering("x".repeat(300)),
            ..running()
        };
        assert!(tooltip(&waiting).chars().count() <= 127);
        assert!(status_line(&waiting).starts_with("Waiting: "));
    }

    #[test]
    fn tone_covers_every_audio_state() {
        let with = |audio| TrayStatus { audio, ..running() };
        assert_eq!(tone(&with(TrayAudio::Running)), Tone::Good);
        assert_eq!(
            tone(&with(TrayAudio::Recovering("unplugged".into()))),
            Tone::Attention
        );
        assert_eq!(tone(&with(TrayAudio::Stopped)), Tone::Quiet);
        assert_eq!(tone(&with(TrayAudio::Unknown)), Tone::Quiet);
    }

    #[test]
    fn a_chosen_device_that_is_missing_reads_not_connected() {
        let entries = menu(&TrayStatus {
            input: Some("unplugged".into()),
            ..running()
        });
        assert!(
            matches!(find(&entries, "Input"), MenuEntry::Submenu { detail: Some(name), .. } if name == "Not connected")
        );
    }

    #[test]
    fn the_route_is_shown_only_while_running() {
        for audio in [
            TrayAudio::Stopped,
            TrayAudio::Recovering("unplugged".into()),
            TrayAudio::Unknown,
        ] {
            let entries = menu(&TrayStatus {
                audio: audio.clone(),
                ..running()
            });
            assert!(
                matches!(
                    &entries[0],
                    MenuEntry::Header {
                        input: None,
                        output: None,
                        ..
                    }
                ),
                "{audio:?}: {:?}",
                entries[0]
            );
        }
    }

    #[test]
    fn only_switches_are_anticipated() {
        let mut status = running();
        anticipate(&mut status, &TrayEvent::SetMonitor(true));
        assert!(status.monitor);

        let before = status.clone();
        for event in [
            TrayEvent::Open,
            TrayEvent::Exit,
            TrayEvent::SetEnabled(false),
            TrayEvent::SetInput(Some("cam".into())),
            TrayEvent::SetOutput(None),
            TrayEvent::LoadPreset("voice".into()),
        ] {
            anticipate(&mut status, &event);
            assert_eq!(status, before, "{event:?}");
        }
    }

    #[test]
    fn the_native_menu_without_a_route_has_one_note() {
        let stopped = TrayStatus {
            audio: TrayAudio::Stopped,
            ..running()
        };
        let notes: Vec<_> = native_entries(menu(&stopped))
            .into_iter()
            .filter_map(|entry| match entry {
                MenuEntry::Note(text) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(notes, vec!["yap · Audio is off".to_owned()]);
    }
}
