//! How real plugin editors fit the space yap has for them, and whether they
//! survive being popped out and docked. Third-party binaries are never
//! committed, so this runs only when pointed at some:
//!
//! * `YAP_VST3_EDITORS` — `LABEL|PATH|CLASSID` entries separated by `;`.
//!
//! Editors are embedded in a hidden window. Only popping one out shows it, for
//! a moment.

use std::sync::Arc;

use micchain_core::chain::PluginRef;
use micchain_engine::host::PluginHost;
use tokio::sync::broadcast;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, EnumChildWindows, EnumWindows, GA_PARENT,
    GW_CHILD, GetAncestor, GetClassNameW, GetClientRect, GetMessageW, GetWindow, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, MSG, PostThreadMessageW, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowPos, WINDOW_EX_STYLE, WM_QUIT, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, w};

/// A hidden window on its own thread, which answers messages like the app does.
struct HiddenParent {
    hwnd: isize,
    thread: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

impl HiddenParent {
    fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let join = std::thread::spawn(move || {
            // SAFETY: a plain window and message loop on this thread.
            unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let hwnd = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("yap editor test"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    1600,
                    1000,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("window");
                tx.send((hwnd.0 as isize, GetCurrentThreadId())).unwrap();
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
                let _ = DestroyWindow(hwnd);
            }
        });
        let (hwnd, thread) = rx.recv().expect("window thread");
        Self {
            hwnd,
            thread,
            join: Some(join),
        }
    }
}

impl Drop for HiddenParent {
    fn drop(&mut self) {
        // SAFETY: ends this object's own message loop.
        unsafe {
            let _ =
                PostThreadMessageW(self.thread, WM_QUIT, Default::default(), Default::default());
        }
        let _ = self.join.take().map(std::thread::JoinHandle::join);
    }
}

unsafe extern "system" fn collect_editor(hwnd: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` is the vector in `editor_windows`, alive throughout.
    unsafe {
        let (mut pid, mut name) = (0u32, [0u16; 64]);
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let length = GetClassNameW(hwnd, &mut name) as usize;
        if pid == std::process::id()
            && String::from_utf16_lossy(&name[..length]) == "YapPluginEditor"
        {
            (*(found.0 as *mut Vec<isize>)).push(hwnd.0 as isize);
        }
    }
    true.into()
}

/// This process's editor windows: inside `parent` and top-level ones.
fn editor_windows(parent: isize) -> Vec<isize> {
    let mut found: Vec<isize> = Vec::new();
    let pointer = LPARAM(&raw mut found as isize);
    // SAFETY: the callback only uses the vector, which outlives both calls.
    unsafe {
        let _ = EnumChildWindows(Some(HWND(parent as *mut _)), Some(collect_editor), pointer);
        let _ = EnumWindows(Some(collect_editor), pointer);
    }
    found
}

fn window_rect(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: a query with a valid out pointer.
    unsafe { GetWindowRect(hwnd, &mut rect) }.expect("window rect");
    rect
}

/// Space windows may use on the monitor `hwnd` is on.
fn work_area(hwnd: HWND) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: queries with a sized local.
    let found = unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    };
    assert!(found);
    info.rcWork
}

/// Space the app's editor pane has in physical pixels, from a narrow window to
/// a large one, then back down to the first.
const PANES: [(i32, i32); 6] = [
    (520, 420),
    (760, 520),
    (1000, 640),
    (1500, 900),
    (800, 600),
    (520, 420),
];

#[tokio::test]
async fn editors_fit_the_pane_and_move_in_and_out_of_it_without_reopening() {
    let Ok(spec) = std::env::var("YAP_VST3_EDITORS") else {
        eprintln!("YAP_VST3_EDITORS not set; skipping");
        return;
    };
    let parent = HiddenParent::new();
    // SAFETY: queries a window that stays open until `parent` is dropped.
    let dpi = unsafe { GetDpiForWindow(HWND(parent.hwnd as *mut _)) };
    println!("parent DPI {dpi}");
    for (index, entry) in spec.split(';').filter(|e| !e.is_empty()).enumerate() {
        let parts: Vec<&str> = entry.splitn(3, '|').collect();
        let [label, path, class] = parts[..] else {
            panic!("LABEL|PATH|CLASSID")
        };
        let (events, _receiver) = broadcast::channel::<Arc<str>>(256);
        let host = PluginHost::start(events).expect("plugin thread starts");
        let id = format!("editor{index}");
        host.load(PluginRef {
            id: id.clone(),
            path: path.into(),
            class_id: class.into(),
            name: label.into(),
            ..Default::default()
        })
        .await
        .expect("loads");

        let small = fits_every_pane(&host, &id, label, parent.hwnd).await;
        moves_in_and_out(&host, &id, label, parent.hwnd, small).await;

        host.close_editor(&id).await.expect("closes");
        assert!(editor_windows(parent.hwnd).is_empty(), "{label}");
        host.shutdown().await;
    }
}

/// Returns the size the editor takes in the smallest pane.
async fn fits_every_pane(host: &PluginHost, id: &str, label: &str, parent: isize) -> (i32, i32) {
    let natural = host.embed_editor(id, parent, (0, 0)).await.expect("embeds");
    println!(
        "{label}: {}x{}, resizable {}",
        natural.width, natural.height, natural.resizable
    );
    let mut in_smallest = Vec::new();
    for (width, height) in PANES {
        let size = host.resize_editor(id, (width, height)).await.expect("fits");
        println!(
            "   pane {width}x{height}: {}x{} zoom {:.2} fits {}",
            size.width, size.height, size.zoom, size.fits
        );
        let context = format!("{label} in {width}x{height}: {size:?}");
        let max_width = (natural.width as f32 * 2.5).ceil() as i32 + 2;
        let max_height = (natural.height as f32 * 2.5).ceil() as i32 + 2;
        assert!(
            size.width <= max_width && size.height <= max_height,
            "overscaled: {context}"
        );
        let fits = size.width <= width && size.height <= height;
        assert_eq!(size.fits, fits, "{context}");
        assert!(fits || !size.resizable, "{context}");
        if size.resizable && natural.width <= width && natural.height <= height {
            assert!(
                size.width >= natural.width - 2,
                "shrunk unnecessarily: {context}"
            );
        }
        let stretch = f64::from(size.width) / f64::from(natural.width)
            - f64::from(size.height) / f64::from(natural.height);
        assert!(stretch.abs() < 0.03, "distorted: {context}");
        // What it draws, not only what it says: a plugin can report a smaller
        // size and go on drawing at full size, cut off.
        let editor = HWND(editor_windows(parent)[0] as *mut _);
        let mut drawn = RECT::default();
        // SAFETY: queries about a live window with a valid out pointer.
        let found = unsafe {
            GetWindow(editor, GW_CHILD).is_ok_and(|child| GetClientRect(child, &mut drawn).is_ok())
        };
        if found {
            assert!(
                (drawn.right - size.width).abs() <= 2 && (drawn.bottom - size.height).abs() <= 2,
                "draws {}x{}: {context}",
                drawn.right,
                drawn.bottom
            );
        }
        if (width, height) == PANES[0] {
            in_smallest.push((size.width, size.height));
        }
    }
    assert_eq!(
        in_smallest[0], in_smallest[1],
        "{label}: depends on history"
    );
    in_smallest[0]
}

async fn moves_in_and_out(
    host: &PluginHost,
    id: &str,
    label: &str,
    parent: isize,
    small: (i32, i32),
) {
    let windows = editor_windows(parent);
    let [editor] = windows[..] else {
        panic!("{label}: expected one editor window, found {windows:?}")
    };
    let mut left_at = None;
    for round in 0..3 {
        let context = format!("{label}, round {round}");
        host.open_editor(id).await.expect("pops out");
        assert_eq!(editor_windows(parent), [editor], "reopened: {context}");
        {
            let window = HWND(editor as *mut _);
            // SAFETY: queries about a live window.
            let (visible, above) = unsafe {
                (
                    IsWindowVisible(window).as_bool(),
                    GetAncestor(window, GA_PARENT).0 as isize,
                )
            };
            assert!(visible && above != parent, "{context}");
            let (at, area) = (window_rect(window), work_area(window));
            assert!(
                at.left >= area.left
                    && at.top >= area.top
                    && at.right <= area.right
                    && at.bottom <= area.bottom,
                "off screen: {context}: {at:?} in {area:?}"
            );
            if let Some(left_at) = left_at {
                assert_eq!((at.left, at.top), left_at, "moved by itself: {context}");
            }
            // As if the user had dragged it.
            let (x, y) = (area.left + 40 + 10 * round, area.top + 30);
            let flags = SWP_NOSIZE | SWP_NOZORDER;
            // SAFETY: moves a live window.
            unsafe { SetWindowPos(window, None, x, y, 0, 0, flags) }.expect("moves");
            left_at = Some((x, y));
        }

        host.embed_editor(id, parent, (5, 7)).await.expect("docks");
        assert_eq!(editor_windows(parent), [editor], "reopened: {context}");
        {
            let window = HWND(editor as *mut _);
            // SAFETY: queries about live windows.
            let (visible, above) = unsafe {
                (
                    IsWindowVisible(window).as_bool(),
                    GetAncestor(window, GA_PARENT).0 as isize,
                )
            };
            assert_eq!(above, parent, "{context}");
            assert!(!visible, "shown before it was placed: {context}");
        }
        let size = host.resize_editor(id, PANES[0]).await.expect("fits");
        assert_eq!((size.width, size.height), small, "{context}");
    }
}
