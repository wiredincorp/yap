//! Native VST3 editor windows. Each plugin's own GUI (`IPlugView`) is attached
//! to a window owned by the plugin thread, in one of two modes:
//!
//! * **Embedded**: a child window inside yap's editor pane. The app passes its
//!   window handle and keeps telling the engine where the pane is; the plugin
//!   still runs in the engine process, so a plugin crash cannot take the app
//!   down. This is the standard way to show out-of-process plugin editors.
//!   The child is layered, so it is composed above the app's WinUI content
//!   instead of drawing underneath it.
//! * **Separate**: a top-level window of its own.
//!
//! Popping an editor out and docking it move the same window between the two
//! modes. The plugin's view stays attached throughout, so it keeps its page,
//! its zoom level and its graphics context, and nothing flickers or reloads.
//!
//! Windows are per-monitor DPI aware; plugins that support content scaling
//! are told the scale. The window procedure never touches host state, only
//! the small editor table below, borrowed briefly, because plugins call back
//! into the host (resizing, messages) from inside calls the host makes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateRectRgn, GetMonitorInfoW, HRGN, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateIconFromResourceEx, CreateWindowExW,
    DefWindowProcW, DestroyWindow, GA_PARENT, GA_ROOT, GW_CHILD, GW_OWNER, GWL_EXSTYLE, GWL_STYLE,
    GetAncestor, GetClientRect, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, HWND_TOP, IDC_ARROW, IsChild, IsIconic, IsWindow, IsWindowVisible,
    LR_DEFAULTCOLOR, LWA_ALPHA, LoadCursorW, PostMessageW, RegisterClassW, SW_HIDE, SW_RESTORE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetLayeredWindowAttributes, SetParent,
    SetWindowLongW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_PARENTNOTIFY, WM_RBUTTONDOWN, WM_SIZE,
    WM_XBUTTONDOWN, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED,
    WS_MAXIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_THICKFRAME,
};
use windows::core::{HSTRING, w};

use super::crash::{CrashSite, PluginScope, crash_key};

const ICON_PNG: &[u8] = include_bytes!("../../../../assets/icon-32.png");
const CLASS_NAME: windows::core::PCWSTR = w!("YapPluginEditor");
/// Sent to child windows after their parent's DPI changed.
const WM_DPICHANGED_AFTERPARENT: u32 = 0x02E3;

struct EditorWindow {
    id: String,
    crash_key: u64,
    hwnd: isize,
    embedded: bool,
    view: ComPtr<IPlugView>,
    scale: Option<ComPtr<IPlugViewContentScaleSupport>>,
    resizable: bool,
    frame: ComWrapper<Frame>,
    /// Size the plugin opened at, at the monitor's scale: its natural size.
    natural: (i32, i32),
    /// Extra content scale applied so a plugin that cannot resize fits; 1 is
    /// its natural size.
    zoom: f32,
}

/// Smallest and largest extra scales for embedded editors.
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 2.0;
const MAX_GROW: f32 = 2.5;

thread_local! {
    /// Set while the host fits an editor, so the sizes it passes through on
    /// the way are not reported to the app as changes the plugin made.
    static FITTING: Cell<bool> = const { Cell::new(false) };
    static EDITORS: RefCell<Vec<EditorWindow>> = const { RefCell::new(Vec::new()) };
    /// Set while the host itself resizes a window, so WM_SIZE does not echo
    /// the size back to the plugin.
    static RESIZING: Cell<bool> = const { Cell::new(false) };
    /// Where each instance's separate window last was, so it opens there again.
    static PLACES: RefCell<HashMap<String, POINT>> = RefCell::new(HashMap::new());
    /// Editors closed from outside a host call, reported by the host later.
    static CLOSED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Embedded editors that changed size, reported to the app so it can
    /// resize the space it reserves.
    static RESIZED: RefCell<Vec<(String, i32, i32)>> = const { RefCell::new(Vec::new()) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

/// Where notices are posted, and the message to post.
static NOTIFY: std::sync::Mutex<Option<(isize, u32)>> = std::sync::Mutex::new(None);

pub(crate) fn set_notify(window: isize, message: u32) {
    *NOTIFY.lock().unwrap() = Some((window, message));
}

/// Attributes queued messages to a tracked container, including messages
/// addressed to a plugin-created child or an owned popup.
pub(crate) fn message_scope(site: &Arc<CrashSite>, mut hwnd: HWND) -> Option<PluginScope> {
    if hwnd.is_invalid() {
        return None;
    }
    EDITORS.with(|editors| {
        let editors = editors.borrow();
        if editors.is_empty() {
            return None;
        }
        while !hwnd.is_invalid() {
            if let Some(editor) = editors.iter().find(|editor| editor.hwnd == hwnd.0 as isize) {
                return Some(site.plugin_key_scope(editor.crash_key));
            }
            // SAFETY: these calls only query window relationships. GA_PARENT
            // excludes owners, which are followed for top-level popups.
            unsafe {
                hwnd = if style_of(hwnd).0.contains(WS_CHILD) {
                    GetAncestor(hwnd, GA_PARENT)
                } else {
                    GetWindow(hwnd, GW_OWNER).unwrap_or_default()
                };
            }
        }
        None
    })
}

/// Editor windows that were made children of the app's window.
static EMBEDDED: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

fn note_embedded(hwnd: HWND) {
    let mut embedded = EMBEDDED.lock().unwrap();
    if !embedded.contains(&(hwnd.0 as isize)) {
        embedded.push(hwnd.0 as isize);
    }
}

/// The app threads whose windows hold an editor now. Asks nothing of the
/// plugin thread, so it works while that hangs.
pub(super) fn parent_threads() -> Vec<u32> {
    let mut threads = Vec::new();
    EMBEDDED.lock().unwrap().retain(|&hwnd| {
        let hwnd = HWND(hwnd as *mut _);
        // SAFETY: plain queries, which fail for a window that is gone.
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return false;
            }
            // One that was moved to a window of its own has no parent.
            if style_of(hwnd).0.contains(WS_CHILD) {
                let thread = GetWindowThreadProcessId(GetAncestor(hwnd, GA_PARENT), None);
                if thread != 0 && !threads.contains(&thread) {
                    threads.push(thread);
                }
            }
        }
        true
    });
    threads
}

fn notify_host() {
    if let Some((window, notice)) = *NOTIFY.lock().unwrap() {
        // SAFETY: posts to the host's own message window.
        unsafe {
            let _ = PostMessageW(Some(HWND(window as *mut _)), notice, WPARAM(0), LPARAM(0));
        }
    }
}

/// The size an embedded editor now has, in physical pixels.
#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorSize {
    pub width: i32,
    pub height: i32,
    pub resizable: bool,
    /// How far it was scaled down to fit; 1 is the plugin's own size.
    pub zoom: f32,
    /// Whether all of it fits the space last asked for.
    pub fits: bool,
}

/// The `IPlugFrame` handed to a view, so it can ask for a new size.
struct Frame {
    hwnd: Cell<isize>,
}

impl Class for Frame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        if view.is_null() || size.is_null() || self.hwnd.get() == 0 {
            return kInvalidArgument;
        }
        let hwnd = HWND(self.hwnd.get() as *mut _);
        // SAFETY: the view and rect come from the plugin for this call.
        unsafe {
            let rect = *size;
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            RESIZING.set(true);
            set_client_size(hwnd, width, height);
            RESIZING.set(false);
            if let Some(view) = ComRef::from_raw(view) {
                view.onSize(size);
            }
            report_resize(hwnd, width, height);
        }
        kResultTrue
    }
}

fn report_resize(hwnd: HWND, width: i32, height: i32) {
    if FITTING.get() {
        return;
    }
    // The plugin chose this size itself, so it is the size to fit from now on.
    EDITORS.with(|editors| {
        let mut editors = editors.borrow_mut();
        if let Some(editor) = editors.iter_mut().find(|e| e.hwnd == hwnd.0 as isize) {
            let natural = |length: i32| (length as f32 / editor.zoom).round() as i32;
            editor.natural = (natural(width), natural(height));
        }
    });
    let embedded = EDITORS.with(|editors| {
        editors
            .borrow()
            .iter()
            .find(|editor| editor.hwnd == hwnd.0 as isize && editor.embedded)
            .map(|editor| editor.id.clone())
    });
    if let Some(id) = embedded {
        RESIZED.with(|resized| resized.borrow_mut().push((id, width, height)));
        notify_host();
    }
}

fn register_class() {
    if REGISTERED.get() {
        return;
    }
    // SAFETY: plain window-class registration on the plugin thread.
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let icon = CreateIconFromResourceEx(ICON_PNG, true, 0x0003_0000, 32, 32, LR_DEFAULTCOLOR)
            .unwrap_or_default();
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&class);
    }
    REGISTERED.set(true);
}

fn style_of(hwnd: HWND) -> (WINDOW_STYLE, WINDOW_EX_STYLE) {
    // SAFETY: reads styles of a window owned by this thread.
    unsafe {
        (
            WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32),
            WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32),
        )
    }
}

/// Sizes the window so its client area is `width` x `height` physical pixels.
fn set_client_size(hwnd: HWND, width: i32, height: i32) {
    let (style, ex_style) = style_of(hwnd);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: width.max(1),
        bottom: height.max(1),
    };
    // SAFETY: window owned by this thread; rect is a local.
    unsafe {
        if style.0 & WS_CHILD.0 == 0 {
            let dpi = GetDpiForWindow(hwnd);
            let _ = AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, dpi);
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

type Found = (
    ComPtr<IPlugView>,
    Option<ComPtr<IPlugViewContentScaleSupport>>,
    bool,
);

fn set_zoom(hwnd: HWND, zoom: f32) {
    EDITORS.with(|editors| {
        let mut editors = editors.borrow_mut();
        if let Some(editor) = editors.iter_mut().find(|e| e.hwnd == hwnd.0 as isize) {
            editor.zoom = zoom;
        }
    });
}

fn find_by_hwnd(hwnd: HWND) -> Option<Found> {
    EDITORS.with(|editors| {
        editors
            .borrow()
            .iter()
            .find(|editor| editor.hwnd == hwnd.0 as isize)
            .map(|editor| (editor.view.clone(), editor.scale.clone(), editor.resizable))
    })
}

fn find_by_id(id: &str) -> Option<(isize, bool)> {
    EDITORS.with(|editors| {
        editors
            .borrow()
            .iter()
            .find(|editor| editor.id == id)
            .map(|editor| (editor.hwnd, editor.embedded))
    })
}

fn is_embedded(hwnd: HWND) -> bool {
    EDITORS.with(|editors| {
        editors
            .borrow()
            .iter()
            .any(|editor| editor.hwnd == hwnd.0 as isize && editor.embedded)
    })
}

/// First visible, enabled plugin child of `container`, or `container` itself.
unsafe fn focus_target(container: HWND) -> HWND {
    // SAFETY: queries window hierarchy on the plugin thread.
    unsafe {
        match GetWindow(container, GW_CHILD) {
            Ok(child)
                if !child.is_invalid()
                    && IsWindowVisible(child).as_bool()
                    && IsWindowEnabled(child).as_bool() =>
            {
                child
            }
            _ => container,
        }
    }
}

fn is_mouse_down_notify(wparam: WPARAM) -> bool {
    matches!(
        (wparam.0 & 0xFFFF) as u32,
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
    )
}

pub(crate) fn open_ids() -> Vec<String> {
    EDITORS.with(|editors| editors.borrow().iter().map(|e| e.id.clone()).collect())
}

/// Editors that went away outside a host call since the last call.
pub(crate) fn take_closed() -> Vec<String> {
    CLOSED.with(|closed| std::mem::take(&mut *closed.borrow_mut()))
}

/// Embedded editors that changed size since the last call.
pub(crate) fn take_resized() -> Vec<(String, i32, i32)> {
    RESIZED.with(|resized| std::mem::take(&mut *resized.borrow_mut()))
}

type Controller = ComPtr<vst3::Steinberg::Vst::IEditController>;

/// Creates the view and attaches it to a new window with `style` under
/// `parent`. Returns the window, the view's size and whether it can resize.
fn attach(
    id: &str,
    title: &str,
    controller: &Controller,
    parent: Option<HWND>,
    position: (i32, i32),
) -> Result<(HWND, EditorSize), String> {
    use vst3::Steinberg::Vst::IEditControllerTrait;
    register_class();
    // SAFETY: SDK view calls and window creation on the plugin thread.
    unsafe {
        let view = ComPtr::from_raw(controller.createView(c"editor".as_ptr()))
            .ok_or("This plugin has no editor window; use yap's controls instead")?;
        if view.isPlatformTypeSupported(kPlatformTypeHWND) != kResultTrue {
            return Err("This plugin's editor does not support Windows windows".into());
        }
        let resizable = view.canResize() == kResultTrue;
        let style = match parent {
            Some(_) => CHILD_STYLE,
            None => window_style(resizable),
        };
        let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let (x, y) = match parent {
            Some(_) => position,
            None => (CW_USEDEFAULT, CW_USEDEFAULT),
        };
        let caption = HSTRING::from(format!("{title} · yap"));
        let create = |ex_style: WINDOW_EX_STYLE| {
            CreateWindowExW(
                ex_style,
                CLASS_NAME,
                &caption,
                style,
                x,
                y,
                640,
                480,
                parent,
                None,
                Some(module.into()),
                None,
            )
        };
        // yap's window is WinUI: its content is a composition layer above the
        // window's own surface, so an ordinary child (and every GDI or OpenGL
        // plugin drawing into it) would be hidden or half-drawn under it. A
        // layered child gets a surface of its own, composed above the app's
        // content. Needs the Windows 8+ manifest (yap-engine.manifest).
        let hwnd = match parent {
            Some(_) => match create(WS_EX_LAYERED) {
                Ok(hwnd) => {
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                    Ok(hwnd)
                }
                Err(_) => create(WINDOW_EX_STYLE(0)),
            },
            None => create(WINDOW_EX_STYLE(0)),
        }
        .map_err(|e| format!("Could not create the editor window: {e}"))?;

        if parent.is_some() {
            note_embedded(hwnd);
        }
        let scale = view.cast::<IPlugViewContentScaleSupport>();
        if let Some(scale) = &scale {
            scale.setContentScaleFactor(GetDpiForWindow(hwnd) as f32 / 96.0);
        }
        let mut size = ViewRect {
            left: 0,
            top: 0,
            right: 640,
            bottom: 480,
        };
        view.getSize(&mut size);
        let (width, height) = (size.right - size.left, size.bottom - size.top);
        RESIZING.set(true);
        set_client_size(hwnd, width, height);
        RESIZING.set(false);

        let frame = ComWrapper::new(Frame {
            hwnd: Cell::new(hwnd.0 as isize),
        });
        let frame_pointer = frame.to_com_ptr::<IPlugFrame>().ok_or("plug frame")?;
        view.setFrame(frame_pointer.as_ptr());
        EDITORS.with(|editors| {
            editors.borrow_mut().push(EditorWindow {
                id: id.to_owned(),
                crash_key: crash_key(id),
                hwnd: hwnd.0 as isize,
                embedded: parent.is_some(),
                view: view.clone(),
                scale: scale.clone(),
                resizable,
                frame,
                natural: (width, height),
                zoom: 1.0,
            });
        });
        if view.attached(hwnd.0, kPlatformTypeHWND) != kResultOk {
            EDITORS.with(|editors| editors.borrow_mut().retain(|e| e.id != id));
            view.setFrame(std::ptr::null_mut());
            let _ = DestroyWindow(hwnd);
            return Err("The plugin could not attach its editor".into());
        }
        // Many VST3 frameworks (e.g., JUCE) ignore content scale calls made
        // before attached(), so re-apply the window's DPI factor now.
        if let Some(scale) = &scale {
            FITTING.set(true);
            scale.setContentScaleFactor(GetDpiForWindow(hwnd) as f32 / 96.0);
            FITTING.set(false);
        }
        // The plugin may have changed its size while attaching.
        let mut size = ViewRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let (width, height) = if view.getSize(&mut size) == kResultOk
            && size.right > size.left
            && size.bottom > size.top
        {
            RESIZING.set(true);
            set_client_size(hwnd, size.right - size.left, size.bottom - size.top);
            RESIZING.set(false);
            (size.right - size.left, size.bottom - size.top)
        } else {
            (width, height)
        };
        EDITORS.with(|editors| {
            if let Some(editor) = editors.borrow_mut().iter_mut().find(|e| e.id == id) {
                editor.natural = (width, height);
            }
        });
        Ok((
            hwnd,
            EditorSize {
                width,
                height,
                resizable,
                zoom: 1.0,
                fits: true,
            },
        ))
    }
}

/// Opens the plugin's own editor in a separate window, or brings an open one
/// to the front. An embedded editor is moved out rather than reopened.
pub(crate) fn open(id: &str, title: &str, controller: &Controller) -> Result<(), String> {
    match find_by_id(id) {
        Some((hwnd, false)) => {
            let hwnd = HWND(hwnd as *mut _);
            // SAFETY: window owned by this thread.
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            return Ok(());
        }
        Some((hwnd, true)) => {
            if pop_out(id, HWND(hwnd as *mut _)) {
                return Ok(());
            }
            close(id);
        }
        None => {}
    }
    let (hwnd, size) = attach(id, title, controller, None, (0, 0))?;
    move_to_place(id, hwnd, None, (size.width, size.height));
    // SAFETY: window owned by this thread. A launcher's show state (for
    // example "hidden") applies to a process's first ShowWindow call, so the
    // second call is the one that reliably shows the window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}

/// Embeds the plugin's editor as a child of `parent` at `position` (physical
/// pixels in the parent's client area). A separate editor window is moved in
/// rather than reopened. The window starts hidden; [`place`] shows it.
pub(crate) fn embed(
    id: &str,
    title: &str,
    controller: &Controller,
    parent: isize,
    position: (i32, i32),
) -> Result<EditorSize, String> {
    let parent = HWND(parent as *mut _);
    // SAFETY: validity check of a handle supplied by the client.
    if parent.is_invalid() || !unsafe { IsWindow(Some(parent)) }.as_bool() {
        return Err("The app window is no longer available".into());
    }
    if let Some((hwnd, embedded)) = find_by_id(id) {
        if !embedded && let Some(size) = dock(id, HWND(hwnd as *mut _), parent, position) {
            return Ok(size);
        }
        close(id);
    }
    let (_, size) = attach(id, title, controller, Some(parent), position)?;
    Ok(size)
}

const CHILD_STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CHILD.0 | WS_CLIPCHILDREN.0 | WS_CLIPSIBLINGS.0);

fn window_style(resizable: bool) -> WINDOW_STYLE {
    let mut style = WS_OVERLAPPEDWINDOW & !WS_MAXIMIZEBOX;
    if !resizable {
        style &= !WS_THICKFRAME;
    }
    style | WS_CLIPCHILDREN
}

fn set_embedded(hwnd: HWND, embedded: bool) -> Option<(ComPtr<IPlugView>, bool, (i32, i32))> {
    EDITORS.with(|editors| {
        let mut editors = editors.borrow_mut();
        let editor = editors.iter_mut().find(|e| e.hwnd == hwnd.0 as isize)?;
        editor.embedded = embedded;
        Some((editor.view.clone(), editor.resizable, editor.natural))
    })
}

/// Turns an embedded editor into a separate window, where it was docked or
/// where its window was last. `false` when Windows refuses the move.
fn pop_out(id: &str, hwnd: HWND) -> bool {
    // SAFETY: windows and views of this thread. Clearing WS_CHILD comes after
    // SetParent, as its documentation asks.
    unsafe {
        let mut docked_at = POINT::default();
        let _ = ClientToScreen(hwnd, &mut docked_at);
        let _ = ShowWindow(hwnd, SW_HIDE);
        SetWindowRgn(hwnd, None, false);
        if SetParent(hwnd, None).is_err() {
            return false;
        }
        let Some((_, resizable, natural)) = set_embedded(hwnd, false) else {
            return false;
        };
        let (_, ex_style) = style_of(hwnd);
        SetWindowLongW(hwnd, GWL_STYLE, window_style(resizable).0 as i32);
        SetWindowLongW(hwnd, GWL_EXSTYLE, (ex_style & !WS_EX_LAYERED).0 as i32);
        // At its own size again, unless the screen is smaller than that.
        let space = work_area(docked_at);
        let room = (
            (space.right - space.left - 32).max(1),
            (space.bottom - space.top - 64).max(1),
        );
        FITTING.set(true);
        let size = fit(hwnd, room, false).map_or(natural, |size| (size.width, size.height));
        FITTING.set(false);
        set_client_size(hwnd, size.0, size.1);
        move_to_place(id, hwnd, Some(docked_at), size);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

/// Turns a separate editor window into a hidden child of `parent`. `None` when
/// Windows refuses the move.
fn dock(id: &str, hwnd: HWND, parent: HWND, position: (i32, i32)) -> Option<EditorSize> {
    remember_place(id, hwnd);
    // SAFETY: windows and views of this thread; `parent` was checked by the
    // caller. Setting WS_CHILD comes before SetParent, as documented.
    unsafe {
        let (_, ex_style) = style_of(hwnd);
        let (_, resizable, _) = set_embedded(hwnd, true)?;
        note_embedded(hwnd);
        let _ = ShowWindow(hwnd, SW_HIDE);
        SetWindowLongW(hwnd, GWL_STYLE, CHILD_STYLE.0 as i32);
        SetWindowLongW(hwnd, GWL_EXSTYLE, (ex_style | WS_EX_LAYERED).0 as i32);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        if SetParent(hwnd, Some(parent)).is_err() {
            return None; // The caller closes it and opens a new one.
        }
        let view = find_by_hwnd(hwnd)?.0;
        let (width, height) = view_size(&view)?;
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            position.0,
            position.1,
            width,
            height,
            SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_HIDEWINDOW,
        );
        Some(EditorSize {
            width,
            height,
            resizable,
            zoom: 1.0,
            fits: true,
        })
    }
}

fn remember_place(id: &str, hwnd: HWND) {
    let mut rect = RECT::default();
    // SAFETY: a window of this thread and a valid out pointer. A minimized
    // window reports a position far off-screen, so keep the older one.
    let known = unsafe { !IsIconic(hwnd).as_bool() && GetWindowRect(hwnd, &mut rect).is_ok() };
    if known {
        let place = POINT {
            x: rect.left,
            y: rect.top,
        };
        PLACES.with(|places| places.borrow_mut().insert(id.to_owned(), place));
    }
}

/// Space windows may use on the monitor nearest to `point`.
fn work_area(point: POINT) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries; `info` is a sized local.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    info.rcWork
}

/// Puts a separate window where it last was, else with its content over
/// `docked_at`, else where Windows put it. Always fully on one screen, with
/// its title bar in reach.
fn move_to_place(id: &str, hwnd: HWND, docked_at: Option<POINT>, size: (i32, i32)) {
    let (style, ex_style) = style_of(hwnd);
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: size.0,
        bottom: size.1,
    };
    let mut current = RECT::default();
    // SAFETY: a window of this thread; every pointer is to a local.
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let _ = AdjustWindowRectExForDpi(&mut frame, style, false, ex_style, dpi);
        let _ = GetWindowRect(hwnd, &mut current);
        let last = PLACES.with(|places| places.borrow().get(id).copied());
        let wanted = last.unwrap_or_else(|| match docked_at {
            Some(at) => POINT {
                x: at.x + frame.left,
                y: at.y + frame.top,
            },
            None => POINT {
                x: current.left,
                y: current.top,
            },
        });
        let area = work_area(wanted);
        let outer = (frame.right - frame.left, frame.bottom - frame.top);
        let x = wanted.x.min(area.right - outer.0).max(area.left);
        let y = wanted.y.min(area.bottom - outer.1).max(area.top);
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            outer.0,
            outer.1,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Moves an embedded editor, clips it to `clip` (parent client coordinates;
/// the visible part of the app's pane) and shows or hides it.
pub(crate) fn place(
    id: &str,
    position: (i32, i32),
    clip: Option<(i32, i32, i32, i32)>,
    visible: bool,
) -> Result<(), String> {
    let (hwnd, embedded) = find_by_id(id).ok_or("The plugin editor is not open")?;
    if !embedded {
        return Err("The plugin editor is in its own window".into());
    }
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: window owned by this thread. SetWindowRgn takes ownership of
    // the region it is given.
    unsafe {
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let region: Option<HRGN> = clip.map(|(x, y, width, height)| {
            // Clip rectangle relative to the editor window's own origin.
            let left = (x - position.0).clamp(0, client.right);
            let top = (y - position.1).clamp(0, client.bottom);
            let right = (x + width - position.0).clamp(left, client.right);
            let bottom = (y + height - position.1).clamp(top, client.bottom);
            CreateRectRgn(left, top, right, bottom)
        });
        SetWindowRgn(hwnd, region, true);
        let show = if visible {
            SWP_SHOWWINDOW
        } else {
            SWP_HIDEWINDOW
        };
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            position.0,
            position.1,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | show,
        );
    }
    Ok(())
}

/// Fits an embedded editor inside `width` x `height` physical pixels and
/// returns the size it took.
///
/// Resizable plugins shrink or grow proportionally (up to `MAX_GROW`) to fit
/// the pane. Fixed-size or minimum-clamped plugins use `IPlugViewContentScaleSupport`
/// when available so they remain readable and fill available screen space.
pub(crate) fn resize(id: &str, width: i32, height: i32) -> Result<EditorSize, String> {
    let (hwnd, embedded) = find_by_id(id).ok_or("The plugin editor is not open")?;
    if !embedded {
        return Err("The plugin editor is in its own window".into());
    }
    FITTING.set(true);
    let size = fit(HWND(hwnd as *mut _), (width.max(1), height.max(1)), true);
    FITTING.set(false);
    size
}

fn fit(hwnd: HWND, space: (i32, i32), allow_grow: bool) -> Result<EditorSize, String> {
    let (view, scale, resizable, natural, mut zoom) = EDITORS
        .with(|editors| {
            editors
                .borrow()
                .iter()
                .find(|editor| editor.hwnd == hwnd.0 as isize)
                .map(|editor| {
                    (
                        editor.view.clone(),
                        editor.scale.clone(),
                        editor.resizable,
                        editor.natural,
                        editor.zoom,
                    )
                })
        })
        .ok_or("The plugin editor is not open")?;
    let fits = |size: (i32, i32)| size.0 <= space.0 && size.1 <= space.1;
    let max_scale = if allow_grow { MAX_GROW } else { 1.0 };
    let fit_ratio = |size: (i32, i32)| {
        let ratio = |avail: i32, current: i32| avail as f32 / current.max(1) as f32;
        ratio(space.0, size.0)
            .min(ratio(space.1, size.1))
            .min(max_scale)
    };
    let scaled =
        |size: (i32, i32), by: f32| ((size.0 as f32 * by) as i32, (size.1 as f32 * by) as i32);

    let mut size = view_size(&view).unwrap_or(natural);
    if resizable {
        // Constraints such as an aspect ratio or a minimum size can return
        // something larger than asked for, so step down from the result.
        let mut ask = scaled(natural, fit_ratio(natural));
        for _ in 0..4 {
            let allowed = constrained(&view, ask);
            size = allowed;
            let ratio = |avail: i32, current: i32| avail as f32 / current.max(1) as f32;
            let by = ratio(space.0, allowed.0)
                .min(ratio(space.1, allowed.1))
                .min(1.0);
            if by >= 1.0 {
                break;
            }
            ask = scaled(ask, by);
        }
        apply_size(hwnd, &view, size);
        if size.0 > natural.0 + 2 || size.1 > natural.1 + 2 {
            let actual = view_size(&view).unwrap_or(size);
            size = actual;
            let mut child = RECT::default();
            // SAFETY: queries a window of this thread and its first child.
            let has_child = unsafe {
                GetWindow(hwnd, GW_CHILD).is_ok_and(|w| GetClientRect(w, &mut child).is_ok())
            };
            if has_child && !draws_at(hwnd, actual) {
                let fallback = (
                    child.right.clamp(1, space.0),
                    child.bottom.clamp(1, space.1),
                );
                apply_size(hwnd, &view, fallback);
                size = view_size(&view).unwrap_or(fallback);
            }
        }
    }
    let natural_fit = fit_ratio(natural);
    let needs_upscale =
        allow_grow && natural_fit >= 1.15 && (zoom > 1.001 || size.0 <= natural.0 + 2);
    if let Some(scale) = scale.filter(|_| !resizable || zoom != 1.0 || !fits(size) || needs_upscale)
    {
        // SAFETY: reads the DPI of a window owned by this thread.
        let base = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        let max_zoom = if allow_grow { MAX_ZOOM } else { 1.0 };
        let wanted = if natural_fit < 1.0 {
            // Whole steps of 1%, rounded down, so it never ends up a pixel over.
            ((natural_fit * 100.0).floor() / 100.0).max(MIN_ZOOM)
        } else if needs_upscale {
            ((natural_fit * 100.0).floor() / 100.0).min(max_zoom)
        } else {
            1.0
        };
        if (wanted - zoom).abs() > 0.001 {
            let accepts = |by: f32| {
                // SAFETY: SDK call on the view's own thread. Plugins resize
                // themselves through IPlugFrame, or report the size afterwards.
                unsafe { scale.setContentScaleFactor(base * by) };
                let taken = view_size(&view)?;
                let across = taken.0 as f32 / natural.0.max(1) as f32;
                let down = taken.1 as f32 / natural.1.max(1) as f32;
                // All of it must follow, or part of the editor is cut off / padded.
                let followed = (across - by).abs() < 0.02 && (down - by).abs() < 0.02;
                (followed && draws_at(hwnd, taken)).then_some(across.min(down))
            };
            // Some plugins only take certain scales.
            let accepted = if wanted < 1.0 {
                let smaller = (0..=10)
                    .map(|step| wanted - 0.01 * step as f32)
                    .take_while(|by| *by > MIN_ZOOM - 0.001);
                let larger = (1..=10)
                    .map(|step| wanted + 0.05 * step as f32)
                    .take_while(|by| *by < 1.0);
                smaller
                    .chain(larger)
                    .chain(std::iter::once(1.0))
                    .find_map(accepts)
            } else if wanted > 1.0 {
                let standard = [2.0f32, 1.75, 1.5, 1.25]
                    .into_iter()
                    .filter(|&s| s <= wanted + 0.001);
                let stepped = (1..=20)
                    .map(|step| wanted - 0.05 * step as f32)
                    .take_while(|by| *by > 1.02);
                std::iter::once(wanted)
                    .chain(standard)
                    .chain(stepped)
                    .chain(std::iter::once(1.0))
                    .find_map(accepts)
            } else {
                accepts(1.0).or_else(|| {
                    // SAFETY: restoring default 1.0x content scale.
                    unsafe { scale.setContentScaleFactor(base) };
                    Some(1.0)
                })
            };
            match accepted {
                Some(taken) => zoom = taken.clamp(MIN_ZOOM, max_zoom),
                // It does not scale as a whole, so put its scale back.
                None => {
                    // SAFETY: as above.
                    unsafe { scale.setContentScaleFactor(base * zoom) };
                }
            }
            size = view_size(&view).unwrap_or(size);
            apply_size(hwnd, &view, size);
        }
    }
    EDITORS.with(|editors| {
        let mut editors = editors.borrow_mut();
        if let Some(editor) = editors.iter_mut().find(|e| e.hwnd == hwnd.0 as isize) {
            editor.zoom = zoom;
        }
    });
    Ok(EditorSize {
        width: size.0,
        height: size.1,
        resizable,
        zoom,
        fits: fits(size),
    })
}

/// Whether the plugin's own window really is this size. Some plugins report a
/// scaled size and keep drawing at full size (soothe2 does), which would cut
/// off the rest with no way to reach it. One without a window of its own
/// cannot be checked, so it does not count.
fn draws_at(hwnd: HWND, size: (i32, i32)) -> bool {
    let mut child = RECT::default();
    // SAFETY: queries about a window of this thread and its first child.
    let found = unsafe {
        GetWindow(hwnd, GW_CHILD).is_ok_and(|window| GetClientRect(window, &mut child).is_ok())
    };
    found && (child.right - size.0).abs() <= 2 && (child.bottom - size.1).abs() <= 2
}

fn view_size(view: &ComPtr<IPlugView>) -> Option<(i32, i32)> {
    let mut rect = ViewRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: SDK call on the view's own thread with a valid out pointer.
    let result = unsafe { view.getSize(&mut rect) };
    let size = (rect.right - rect.left, rect.bottom - rect.top);
    (result == kResultOk && size.0 > 0 && size.1 > 0).then_some(size)
}

/// The nearest size the plugin allows.
fn constrained(view: &ComPtr<IPlugView>, size: (i32, i32)) -> (i32, i32) {
    let mut rect = ViewRect {
        left: 0,
        top: 0,
        right: size.0.max(1),
        bottom: size.1.max(1),
    };
    // SAFETY: SDK call on the view's own thread with a valid pointer. Plugins
    // without constraints leave the rectangle alone.
    unsafe { view.checkSizeConstraint(&mut rect) };
    (
        (rect.right - rect.left).max(1),
        (rect.bottom - rect.top).max(1),
    )
}

/// Makes the window and the plugin's view this size.
fn apply_size(hwnd: HWND, view: &ComPtr<IPlugView>, size: (i32, i32)) {
    let mut rect = ViewRect {
        left: 0,
        top: 0,
        right: size.0,
        bottom: size.1,
    };
    RESIZING.set(true);
    set_client_size(hwnd, size.0, size.1);
    RESIZING.set(false);
    // SAFETY: SDK call on the view's own thread with a valid pointer.
    unsafe { view.onSize(&mut rect) };
}

/// Closes the plugin's editor only if it is embedded, leaving a separate
/// window alone. Returns `false` when no embedded editor was open.
pub(crate) fn close_embedded(id: &str) -> bool {
    matches!(find_by_id(id), Some((_, true))) && detach(id, true)
}

/// Detaches and destroys an editor. Returns `false` when none was open.
pub(crate) fn close(id: &str) -> bool {
    detach(id, true)
}

fn detach(id: &str, destroy: bool) -> bool {
    let editor = EDITORS.with(|editors| {
        let mut editors = editors.borrow_mut();
        let index = editors.iter().position(|editor| editor.id == id)?;
        Some(editors.remove(index))
    });
    let Some(editor) = editor else {
        return false;
    };
    if !editor.embedded {
        remember_place(id, HWND(editor.hwnd as *mut _));
    }
    // SAFETY: SDK detach on the plugin thread, then destroy our own window.
    unsafe {
        editor.view.removed();
        editor.view.setFrame(std::ptr::null_mut());
        editor.frame.hwnd.set(0);
        let hwnd = HWND(editor.hwnd as *mut _);
        if destroy && IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
    }
    true
}

/// Closes an editor whose window went away outside a host call (the user
/// closed it, or the app window it was embedded in was destroyed).
fn closed_externally(hwnd: HWND, destroy: bool) {
    let id = EDITORS.with(|editors| {
        editors
            .borrow()
            .iter()
            .find(|editor| editor.hwnd == hwnd.0 as isize)
            .map(|editor| editor.id.clone())
    });
    if let Some(id) = id {
        detach(&id, destroy);
        CLOSED.with(|closed| closed.borrow_mut().push(id));
        notify_host();
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PARENTNOTIFY if is_mouse_down_notify(wparam) && is_embedded(hwnd) => {
            // SAFETY: window queries and focus/activation on the plugin thread
            // for a live embedded container whose child just received a click.
            unsafe {
                // Ensure yap's top-level window is foreground before the plugin
                // opens a popup menu. Frameworks such as JUCE 6+ check whether
                // GetAncestor(hwnd, GA_ROOT) == GetForegroundWindow() and
                // immediately dismiss the popup if foreground has not settled.
                let root = GetAncestor(hwnd, GA_ROOT);
                if !root.is_invalid() && GetForegroundWindow() != root {
                    let _ = SetForegroundWindow(root);
                }
                // Move Win32 keyboard focus out of yap's WinUI InputSite into
                // the plugin hierarchy when focus is still outside this editor,
                // so Esc/arrow keys and focus-sensitive popups reach the plugin.
                let focus = GetFocus();
                if focus != hwnd && !IsChild(hwnd, focus).as_bool() {
                    let _ = SetFocus(Some(focus_target(hwnd)));
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
        }
        WM_SIZE if !RESIZING.get() => {
            if let Some((view, _, true)) = find_by_hwnd(hwnd) {
                let mut client = RECT::default();
                // SAFETY: window owned by this thread; SDK calls on its view.
                unsafe {
                    let _ = GetClientRect(hwnd, &mut client);
                    let mut size = ViewRect {
                        left: 0,
                        top: 0,
                        right: client.right,
                        bottom: client.bottom,
                    };
                    if view.checkSizeConstraint(&mut size) == kResultTrue
                        && (size.right != client.right || size.bottom != client.bottom)
                    {
                        RESIZING.set(true);
                        set_client_size(hwnd, size.right - size.left, size.bottom - size.top);
                        RESIZING.set(false);
                    }
                    view.onSize(&mut size);
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some((_, Some(scale), _)) = find_by_hwnd(hwnd) {
                // SAFETY: SDK call on the view's own thread.
                unsafe {
                    scale.setContentScaleFactor(f32::from((wparam.0 & 0xFFFF) as u16) / 96.0)
                };
            }
            // SAFETY: lParam is the suggested window rectangle for this message.
            unsafe {
                let suggested = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }
        WM_DPICHANGED_AFTERPARENT => {
            // An embedded editor moved to a monitor with another scale.
            if let Some((view, scale, _)) = find_by_hwnd(hwnd) {
                // SAFETY: SDK calls on the view's own thread.
                unsafe {
                    if let Some(scale) = scale {
                        // The natural size is taken from what it reports next.
                        set_zoom(hwnd, 1.0);
                        scale.setContentScaleFactor(GetDpiForWindow(hwnd) as f32 / 96.0);
                    }
                    let mut size = ViewRect {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    if view.getSize(&mut size) == kResultOk {
                        let (width, height) = (size.right - size.left, size.bottom - size.top);
                        RESIZING.set(true);
                        set_client_size(hwnd, width, height);
                        RESIZING.set(false);
                        view.onSize(&mut size);
                        report_resize(hwnd, width, height);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if find_by_hwnd(hwnd).is_some() {
                closed_externally(hwnd, true);
            } else {
                // SAFETY: an untracked window of ours; just destroy it.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // Still tracked here means the window is being destroyed from
            // outside, typically because the app window it lived in closed.
            if find_by_hwnd(hwnd).is_some() {
                closed_externally(hwnd, false);
            }
            LRESULT(0)
        }
        // SAFETY: default processing for everything else.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{WM_CREATE, WM_LBUTTONUP};

    #[test]
    fn mouse_down_parent_notify_matches_button_presses_only() {
        assert!(is_mouse_down_notify(WPARAM(WM_LBUTTONDOWN as usize)));
        assert!(is_mouse_down_notify(WPARAM(WM_RBUTTONDOWN as usize)));
        assert!(is_mouse_down_notify(WPARAM(WM_MBUTTONDOWN as usize)));
        assert!(is_mouse_down_notify(WPARAM(
            WM_XBUTTONDOWN as usize | (1usize << 16)
        )));
        assert!(!is_mouse_down_notify(WPARAM(WM_CREATE as usize)));
        assert!(!is_mouse_down_notify(WPARAM(WM_LBUTTONUP as usize)));
    }
}
