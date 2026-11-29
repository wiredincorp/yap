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
//! Windows are per-monitor DPI aware; plugins that support content scaling
//! are told the scale. The window procedure never touches host state, only
//! the small editor table below, borrowed briefly, because plugins call back
//! into the host (resizing, messages) from inside calls the host makes.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, HRGN, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateIconFromResourceEx, CreateWindowExW,
    DefWindowProcW, DestroyWindow, GA_PARENT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetClientRect, GetWindow, GetWindowLongW, HWND_TOP, IDC_ARROW, IsWindow, LR_DEFAULTCOLOR,
    LWA_ALPHA, LoadCursorW, PostMessageW, RegisterClassW, SW_RESTORE, SW_SHOW, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE,
    WM_DESTROY, WM_DPICHANGED, WM_SIZE, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_LAYERED, WS_MAXIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_THICKFRAME,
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
}

thread_local! {
    static EDITORS: RefCell<Vec<EditorWindow>> = const { RefCell::new(Vec::new()) };
    /// Set while the host itself resizes a window, so WM_SIZE does not echo
    /// the size back to the plugin.
    static RESIZING: Cell<bool> = const { Cell::new(false) };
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
            Some(_) => WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            None => {
                let mut style = WS_OVERLAPPEDWINDOW & !WS_MAXIMIZEBOX;
                if !resizable {
                    style &= !WS_THICKFRAME;
                }
                style | WS_CLIPCHILDREN
            }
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
                scale,
                resizable,
                frame,
            });
        });
        if view.attached(hwnd.0, kPlatformTypeHWND) != kResultOk {
            EDITORS.with(|editors| editors.borrow_mut().retain(|e| e.id != id));
            view.setFrame(std::ptr::null_mut());
            let _ = DestroyWindow(hwnd);
            return Err("The plugin could not attach its editor".into());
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
        Ok((
            hwnd,
            EditorSize {
                width,
                height,
                resizable,
            },
        ))
    }
}

/// Opens the plugin's own editor in a separate window, or brings an open one
/// to the front. An embedded editor for the plugin is closed first.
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
        Some((_, true)) => {
            close(id);
        }
        None => {}
    }
    let (hwnd, _) = attach(id, title, controller, None, (0, 0))?;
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
/// pixels in the parent's client area). A separate editor window for the
/// plugin is closed first. The window starts hidden; [`place`] shows it.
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
    if find_by_id(id).is_some() {
        close(id);
    }
    let (_, size) = attach(id, title, controller, Some(parent), position)?;
    Ok(size)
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

/// Resizes an embedded editor that supports resizing to fit width x height
/// physical pixels, within the plugin's own size limits. Returns the size it took.
pub(crate) fn resize(id: &str, width: i32, height: i32) -> Result<EditorSize, String> {
    let (hwnd, embedded) = find_by_id(id).ok_or("The plugin editor is not open")?;
    if !embedded {
        return Err("The plugin editor is in its own window".into());
    }
    let hwnd = HWND(hwnd as *mut _);
    let (view, _, resizable) = find_by_hwnd(hwnd).ok_or("The plugin editor is not open")?;
    let mut size = ViewRect {
        left: 0,
        top: 0,
        right: width.max(1),
        bottom: height.max(1),
    };
    // SAFETY: SDK calls on the view's own thread; our own child window.
    unsafe {
        if resizable {
            view.checkSizeConstraint(&mut size);
            RESIZING.set(true);
            set_client_size(hwnd, size.right - size.left, size.bottom - size.top);
            RESIZING.set(false);
            view.onSize(&mut size);
        } else {
            view.getSize(&mut size);
        }
    }
    Ok(EditorSize {
        width: size.right - size.left,
        height: size.bottom - size.top,
        resizable,
    })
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
