//! The tray flyout: a Windows 11 style popup with the Mica backdrop.
//!
//! A native menu can only be as wide as its longest line and draws on an
//! opaque background, so the tray uses this instead: a fixed-width popup
//! drawn with Direct2D and DirectWrite over the system Mica material, with
//! rounded corners, in the Windows light or dark mode. Switches stay open so
//! several can be flipped; Input, Output and Preset open as pages inside the
//! flyout. It closes when it loses focus, like the system's own flyouts.
//!
//! Everything runs on the tray thread.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HTCLIENT,
    IDC_ARROW, LoadCursorW, RegisterClassW, SPI_GETHIGHCONTRAST, SPI_GETSCREENREADER, SW_SHOW,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, ShowWindow, SystemParametersInfoW,
    WA_INACTIVE, WM_ACTIVATE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{BOOL, w};
use windows_numerics::Vector2;

use super::{
    Glyph, MenuEntry, Tone, TrayEvent, TrayStatus, anticipate, current_status, dark_mode, emit,
    menu,
};

/// Width in device-independent pixels, like the Windows 11 tray flyouts.
const WIDTH: f32 = 300.0;
const PAD: f32 = 4.0;
const ROW: f32 = 36.0;
const NOTE_ROW: f32 = 32.0;
const SEPARATOR: f32 = 9.0;
/// Distance from the cursor or the taskbar edge.
const GAP: i32 = 8;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Frames redrawn in a row after the device is lost, before waiting for the next change.
const LOST_FRAME_RETRIES: u8 = 3;

thread_local! {
    static FLYOUT: RefCell<Option<Flyout>> = const { RefCell::new(None) };
}

/// Whether to use the native menu: it is exposed to screen readers and
/// follows high-contrast colours, which this custom-drawn flyout is not.
pub(super) fn prefer_native() -> bool {
    // SAFETY: each call fills one plain value of the documented size.
    unsafe {
        let mut reader = BOOL(0);
        let screen_reader = SystemParametersInfoW(
            SPI_GETSCREENREADER,
            0,
            Some((&raw mut reader).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && reader.as_bool();
        let mut contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let high_contrast = SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && contrast.dwFlags.contains(HCF_HIGHCONTRASTON);
        screen_reader || high_contrast
    }
}

/// Opens the flyout at the cursor. Returns false when it cannot be shown,
/// so the caller can fall back to the native menu.
pub(super) fn show(owner: HWND) -> bool {
    close();
    match Flyout::open(owner) {
        Some(flyout) => {
            let window = flyout.window;
            FLYOUT.with(|slot| *slot.borrow_mut() = Some(flyout));
            // SAFETY: shows and focuses the window created above, on this thread.
            unsafe {
                let _ = ShowWindow(window, SW_SHOW);
                let _ = SetForegroundWindow(window);
            }
            true
        }
        None => false,
    }
}

/// The engine reported a new status: show it if the flyout is open.
pub(super) fn status_changed() {
    with_flyout(|flyout| {
        flyout.status = current_status();
        flyout.relayout();
    });
}

pub(super) fn close() {
    if let Some(flyout) = FLYOUT.with(|slot| slot.borrow_mut().take()) {
        // SAFETY: destroys the flyout window this thread created.
        unsafe {
            let _ = DestroyWindow(flyout.window);
        }
    }
}

fn with_flyout<R>(action: impl FnOnce(&mut Flyout) -> R) -> Option<R> {
    FLYOUT.with(|slot| slot.borrow_mut().as_mut().map(action))
}

#[derive(Clone)]
enum RowKind {
    Entry(MenuEntry),
    /// Leads back to the main page from a page of choices.
    Back(String),
}

struct Row {
    top: f32,
    height: f32,
    kind: RowKind,
}

impl Row {
    fn interactive(&self) -> bool {
        match &self.kind {
            RowKind::Back(_) => true,
            RowKind::Entry(MenuEntry::Item { enabled, .. }) => *enabled,
            RowKind::Entry(MenuEntry::Submenu { .. }) => true,
            RowKind::Entry(_) => false,
        }
    }
}

struct Palette {
    text: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    tertiary: D2D1_COLOR_F,
    disabled: D2D1_COLOR_F,
    hover: D2D1_COLOR_F,
    pressed: D2D1_COLOR_F,
    divider: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    on_accent: D2D1_COLOR_F,
    attention: D2D1_COLOR_F,
    switch_off: D2D1_COLOR_F,
}

const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// The Windows 11 (WinUI) text and fill colours, with yap's accent.
fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            text: rgba(255, 255, 255, 1.0),
            secondary: rgba(255, 255, 255, 0.786),
            tertiary: rgba(255, 255, 255, 0.544),
            disabled: rgba(255, 255, 255, 0.363),
            hover: rgba(255, 255, 255, 0.061),
            pressed: rgba(255, 255, 255, 0.042),
            divider: rgba(255, 255, 255, 0.084),
            accent: rgba(0xA6, 0xFF, 0x00, 1.0),
            on_accent: rgba(0, 0, 0, 1.0),
            attention: rgba(0xFF, 0xC4, 0x00, 1.0),
            switch_off: rgba(255, 255, 255, 0.544),
        }
    } else {
        Palette {
            text: rgba(0, 0, 0, 0.894),
            secondary: rgba(0, 0, 0, 0.62),
            tertiary: rgba(0, 0, 0, 0.447),
            disabled: rgba(0, 0, 0, 0.361),
            hover: rgba(0, 0, 0, 0.037),
            pressed: rgba(0, 0, 0, 0.024),
            divider: rgba(0, 0, 0, 0.08),
            accent: rgba(0x3F, 0x73, 0x00, 1.0),
            on_accent: rgba(255, 255, 255, 1.0),
            attention: rgba(0x9D, 0x5D, 0x00, 1.0),
            switch_off: rgba(0, 0, 0, 0.447),
        }
    }
}

struct Text {
    body: IDWriteTextFormat,
    strong: IDWriteTextFormat,
    title: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    caption_end: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    small_icon: IDWriteTextFormat,
}

struct Flyout {
    window: HWND,
    owner: HWND,
    factory: ID2D1Factory,
    write: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    text: Text,
    palette: Palette,
    dpi: f32,
    /// Where the flyout may go: the work area of the cursor's display.
    work: RECT,
    cursor: POINT,
    status: TrayStatus,
    /// `None` is the main page; otherwise the title of the page of choices.
    page: Option<String>,
    rows: Vec<Row>,
    hover: Option<usize>,
    pressed: Option<usize>,
    scroll: f32,
    content: f32,
    tracking: bool,
    /// Frames lost in a row; see [`LOST_FRAME_RETRIES`].
    lost_frames: u8,
}

impl Flyout {
    fn open(owner: HWND) -> Option<Self> {
        // SAFETY: plain factory and window creation on this thread.
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let text = Text::create(&write)?;

            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);

            let class = w!("YapTrayFlyout");
            let module = GetModuleHandleW(None).ok()?;
            let class_info = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: module.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                style: CS_DROPSHADOW,
                ..Default::default()
            };
            RegisterClassW(&class_info);
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class,
                w!("yap"),
                // A sizing frame is what makes DWM draw the backdrop; WM_NCCALCSIZE
                // below hides it, so the client area is the whole window.
                WS_POPUP | WS_THICKFRAME,
                0,
                0,
                1,
                1,
                Some(owner),
                None,
                Some(module.into()),
                None,
            )
            .ok()?;

            let dark = dark_mode::system_is_dark();
            let dark_flag = BOOL::from(dark);
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark_flag).cast(),
                size_of::<BOOL>() as u32,
            );
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corners).cast(),
                size_of_val(&corners) as u32,
            );
            let backdrop = DWMSBT_MAINWINDOW;
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&raw const backdrop).cast(),
                size_of_val(&backdrop) as u32,
            );
            // The whole client area is "frame", so the backdrop shows through
            // wherever the flyout draws nothing.
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(window, &margins);

            let mut flyout = Self {
                window,
                owner,
                factory,
                write,
                target: None,
                text,
                palette: palette(dark),
                dpi: dpi_y.max(96) as f32,
                work: info.rcWork,
                cursor,
                status: current_status(),
                page: None,
                rows: Vec::new(),
                hover: None,
                pressed: None,
                scroll: 0.0,
                content: 0.0,
                tracking: false,
                lost_frames: 0,
            };
            flyout.relayout();
            Some(flyout)
        }
    }

    fn px(&self, dips: f32) -> i32 {
        (dips * self.dpi / 96.0).round() as i32
    }

    fn entries(&self) -> Vec<MenuEntry> {
        let main = menu(&self.status);
        match &self.page {
            None => main,
            Some(title) => main
                .into_iter()
                .find_map(|entry| match entry {
                    MenuEntry::Submenu { text, entries, .. } if &text == title => Some(entries),
                    _ => None,
                })
                .unwrap_or_default(),
        }
    }

    /// Rebuilds the rows for the current page and fits the window to them.
    fn relayout(&mut self) {
        let mut rows = Vec::new();
        let mut top = PAD;
        if let Some(title) = &self.page {
            rows.push(Row {
                top,
                height: 40.0,
                kind: RowKind::Back(title.clone()),
            });
            top += 40.0;
            rows.push(Row {
                top,
                height: SEPARATOR,
                kind: RowKind::Entry(MenuEntry::Separator),
            });
            top += SEPARATOR;
        }
        for entry in self.entries() {
            let height = match &entry {
                MenuEntry::Header { input, output, .. } => {
                    if input.is_some() && output.is_some() {
                        78.0
                    } else {
                        46.0
                    }
                }
                MenuEntry::Note(_) => NOTE_ROW,
                MenuEntry::Separator => SEPARATOR,
                MenuEntry::Item { .. } | MenuEntry::Submenu { .. } => ROW,
            };
            rows.push(Row {
                top,
                height,
                kind: RowKind::Entry(entry),
            });
            top += height;
        }
        self.content = top + PAD;
        self.rows = rows;
        if self
            .hover
            .is_some_and(|index| index >= self.rows.len() || !self.rows[index].interactive())
        {
            self.hover = None;
        }
        self.place();
    }

    /// Sizes the window to its content and keeps it inside the work area,
    /// above the cursor (the taskbar) when there is room, as Windows does.
    fn place(&mut self) {
        let width = self.px(WIDTH);
        let room = (self.work.bottom - self.work.top - 2 * GAP).max(self.px(120.0));
        let height = self.px(self.content).min(room);
        let view = height as f32 * 96.0 / self.dpi;
        self.scroll = self.scroll.clamp(0.0, (self.content - view).max(0.0));

        let mut x = self.cursor.x - width / 2;
        x = x.clamp(
            self.work.left + GAP,
            (self.work.right - GAP - width).max(self.work.left),
        );
        let above = self.cursor.y.min(self.work.bottom) - GAP - height;
        let y = if above >= self.work.top + GAP {
            above
        } else {
            (self.cursor.y.max(self.work.top) + GAP).min(self.work.bottom - height)
        };
        // SAFETY: moves this thread's own window.
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
            };
            let _ = SetWindowPos(
                self.window,
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            if let Some(target) = &self.target {
                let _ = target.Resize(&D2D_SIZE_U {
                    width: width as u32,
                    height: height as u32,
                });
            }
            let _ = InvalidateRect(Some(self.window), None, false);
        }
    }

    fn row_at(&self, y_px: i32) -> Option<usize> {
        let y = y_px as f32 * 96.0 / self.dpi + self.scroll;
        self.rows
            .iter()
            .position(|row| y >= row.top && y < row.top + row.height)
            .filter(|&index| self.rows[index].interactive())
    }

    /// Carries out a row. Switches keep the flyout open; other actions close it.
    fn activate(&mut self, index: usize) -> Option<TrayEvent> {
        let row = self.rows.get(index)?;
        match row.kind.clone() {
            RowKind::Back(_) => {
                self.navigate(None);
                None
            }
            RowKind::Entry(MenuEntry::Submenu { text, .. }) => {
                self.navigate(Some(text));
                None
            }
            RowKind::Entry(MenuEntry::Item {
                enabled: true,
                switch,
                event,
                ..
            }) => {
                if switch {
                    anticipate(&mut self.status, &event);
                    self.relayout();
                    emit(event);
                    None
                } else {
                    Some(event)
                }
            }
            RowKind::Entry(_) => None,
        }
    }

    fn navigate(&mut self, page: Option<String>) {
        self.page = page;
        self.scroll = 0.0;
        self.relayout();
        self.hover = self.rows.iter().position(Row::interactive);
    }

    fn step(&mut self, forward: bool) {
        let count = self.rows.len();
        if count == 0 {
            return;
        }
        let mut index = self.hover.unwrap_or(if forward { count - 1 } else { 0 });
        for _ in 0..count {
            index = if forward {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            };
            if self.rows[index].interactive() {
                self.hover = Some(index);
                self.reveal(index);
                self.invalidate();
                return;
            }
        }
    }

    fn reveal(&mut self, index: usize) {
        let mut client = RECT::default();
        // SAFETY: reads this window's client size.
        unsafe {
            let _ =
                windows::Win32::UI::WindowsAndMessaging::GetClientRect(self.window, &mut client);
        }
        let view = client.bottom as f32 * 96.0 / self.dpi;
        let row = &self.rows[index];
        if row.top < self.scroll {
            self.scroll = row.top - PAD;
        } else if row.top + row.height > self.scroll + view {
            self.scroll = row.top + row.height + PAD - view;
        }
        self.scroll = self.scroll.clamp(0.0, (self.content - view).max(0.0));
    }

    fn invalidate(&self) {
        // SAFETY: asks for a repaint of this thread's window.
        unsafe {
            let _ = InvalidateRect(Some(self.window), None, false);
        }
    }

    fn ensure_target(&mut self) -> Option<ID2D1HwndRenderTarget> {
        if self.target.is_none() {
            let mut client = RECT::default();
            // SAFETY: creates a render target for this thread's window.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(
                    self.window,
                    &mut client,
                );
                let properties = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: self.dpi,
                    dpiY: self.dpi,
                    ..Default::default()
                };
                let window = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.window,
                    pixelSize: D2D_SIZE_U {
                        width: client.right.max(1) as u32,
                        height: client.bottom.max(1) as u32,
                    },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                let target = self
                    .factory
                    .CreateHwndRenderTarget(&properties, &window)
                    .ok()?;
                target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                self.target = Some(target);
            }
        }
        self.target.clone()
    }

    fn paint(&mut self) {
        // Validate whatever happens below, so a frame that cannot be drawn
        // does not make Windows send WM_PAINT again at once, forever.
        // SAFETY: validates this thread's window.
        unsafe {
            let _ = ValidateRect(Some(self.window), None);
        }
        let Some(target) = self.ensure_target() else {
            return;
        };
        // SAFETY: one Direct2D frame on this thread's render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            let painter = Painter {
                target: &target,
                write: &self.write,
                text: &self.text,
                palette: &self.palette,
            };
            for (index, row) in self.rows.iter().enumerate() {
                let top = row.top - self.scroll;
                let state = if self.pressed == Some(index) && self.hover == Some(index) {
                    State::Pressed
                } else if self.hover == Some(index) {
                    State::Hover
                } else {
                    State::Rest
                };
                painter.row(&row.kind, top, row.height, state);
            }
            if target.EndDraw(None, None).is_err() {
                // The device was lost: draw again on a new target, a few times at most.
                self.target = None;
                self.lost_frames = self.lost_frames.saturating_add(1);
                if self.lost_frames <= LOST_FRAME_RETRIES {
                    self.invalidate();
                }
            } else {
                self.lost_frames = 0;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Rest,
    Hover,
    Pressed,
}

impl Text {
    fn create(write: &IDWriteFactory) -> Option<Self> {
        let format =
            |family, weight: DWRITE_FONT_WEIGHT, size: f32, align: DWRITE_TEXT_ALIGNMENT| {
                // SAFETY: creates and configures a DirectWrite text format.
                unsafe {
                    let format = write
                        .CreateTextFormat(
                            family,
                            None::<&windows::Win32::Graphics::DirectWrite::IDWriteFontCollection>,
                            weight,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            size,
                            w!("en-us"),
                        )
                        .ok()?;
                    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
                    format.SetTextAlignment(align).ok()?;
                    format
                        .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)
                        .ok()?;
                    // Long device names end in an ellipsis instead of widening the flyout.
                    let ellipsis = write.CreateEllipsisTrimmingSign(&format).ok()?;
                    let trimming = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    };
                    format.SetTrimming(&trimming, &ellipsis).ok()?;
                    Some(format)
                }
            };
        let ui = w!("Segoe UI Variable Text");
        let icons = w!("Segoe Fluent Icons");
        Some(Self {
            body: format(
                ui,
                DWRITE_FONT_WEIGHT_NORMAL,
                14.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
            strong: format(
                ui,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                14.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
            title: format(
                w!("Segoe UI Variable Display"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                16.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
            caption: format(
                ui,
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
            caption_end: format(
                ui,
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            )?,
            detail: format(
                ui,
                DWRITE_FONT_WEIGHT_NORMAL,
                13.0,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            )?,
            icon: format(
                icons,
                DWRITE_FONT_WEIGHT_NORMAL,
                16.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            small_icon: format(
                icons,
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
        })
    }
}

struct Painter<'a> {
    target: &'a ID2D1HwndRenderTarget,
    write: &'a IDWriteFactory,
    text: &'a Text,
    palette: &'a Palette,
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

impl Painter<'_> {
    fn brush(&self, color: &D2D1_COLOR_F) -> Option<ID2D1SolidColorBrush> {
        // SAFETY: creates a brush on the live render target.
        unsafe { self.target.CreateSolidColorBrush(color, None).ok() }
    }

    fn text(&self, text: &str, format: &IDWriteTextFormat, area: D2D_RECT_F, color: &D2D1_COLOR_F) {
        let Some(brush) = self.brush(color) else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: draws text inside the frame begun in `paint`.
        unsafe {
            self.target.DrawText(
                &wide,
                format,
                &area,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn glyph(
        &self,
        glyph: Glyph,
        format: &IDWriteTextFormat,
        area: D2D_RECT_F,
        color: &D2D1_COLOR_F,
    ) {
        let character = char::from_u32(glyph as u32).unwrap_or(' ').to_string();
        self.text(&character, format, area, color);
    }

    fn fill(&self, area: D2D_RECT_F, radius: f32, color: &D2D1_COLOR_F) {
        let Some(brush) = self.brush(color) else {
            return;
        };
        // SAFETY: draws inside the frame begun in `paint`.
        unsafe {
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: area,
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
    }

    fn width_of(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: measures text with a temporary layout.
        unsafe {
            let Ok(layout) = self.write.CreateTextLayout(&wide, format, 1000.0, 100.0) else {
                return 0.0;
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                metrics.widthIncludingTrailingWhitespace
            } else {
                0.0
            }
        }
    }

    fn row(&self, kind: &RowKind, top: f32, height: f32, state: State) {
        let palette = self.palette;
        let bottom = top + height;
        let highlight = match state {
            State::Rest => None,
            State::Hover => Some(&palette.hover),
            State::Pressed => Some(&palette.pressed),
        };
        if let Some(color) = highlight {
            self.fill(rect(PAD, top + 2.0, WIDTH - PAD, bottom - 2.0), 4.0, color);
        }
        let icon_area = rect(14.0, top, 34.0, bottom);
        let label_left = 46.0;
        match kind {
            RowKind::Back(title) => {
                self.glyph(Glyph::Back, &self.text.small_icon, icon_area, &palette.text);
                self.text(
                    title,
                    &self.text.strong,
                    rect(label_left, top, WIDTH - 16.0, bottom),
                    &palette.text,
                );
            }
            RowKind::Entry(MenuEntry::Separator) => {
                if let Some(brush) = self.brush(&palette.divider) {
                    let y = top + SEPARATOR / 2.0;
                    // SAFETY: draws inside the frame begun in `paint`.
                    unsafe {
                        self.target.DrawLine(
                            Vector2 { X: 0.0, Y: y },
                            Vector2 { X: WIDTH, Y: y },
                            &brush,
                            1.0,
                            None,
                        );
                    }
                }
            }
            RowKind::Entry(MenuEntry::Note(note)) => {
                self.text(
                    note,
                    &self.text.body,
                    rect(label_left, top, WIDTH - 16.0, bottom),
                    &palette.tertiary,
                );
            }
            RowKind::Entry(MenuEntry::Header {
                status,
                tone,
                input,
                output,
            }) => {
                let line = top + 8.0;
                self.text(
                    "yap",
                    &self.text.title,
                    rect(16.0, line, 120.0, line + 30.0),
                    &palette.text,
                );
                let status_color = match tone {
                    Tone::Good => &palette.accent,
                    Tone::Attention => &palette.attention,
                    Tone::Quiet => &palette.tertiary,
                };
                let right = WIDTH - 16.0;
                let status_width = self
                    .width_of(status, &self.text.caption_end)
                    .min(WIDTH - 110.0);
                self.text(
                    status,
                    &self.text.caption_end,
                    rect(right - status_width - 2.0, line, right, line + 30.0),
                    &palette.secondary,
                );
                if let Some(brush) = self.brush(status_color) {
                    let dot = D2D1_ELLIPSE {
                        point: Vector2 {
                            X: right - status_width - 10.0,
                            Y: line + 15.0,
                        },
                        radiusX: 3.5,
                        radiusY: 3.5,
                    };
                    // SAFETY: draws inside the frame begun in `paint`.
                    unsafe { self.target.FillEllipse(&dot, &brush) };
                }
                if let (Some(input), Some(output)) = (input, output) {
                    for (index, (label, name)) in
                        [("In", input), ("Out", output)].into_iter().enumerate()
                    {
                        let y = line + 32.0 + index as f32 * 18.0;
                        self.text(
                            label,
                            &self.text.caption,
                            rect(16.0, y, 44.0, y + 18.0),
                            &palette.tertiary,
                        );
                        self.text(
                            name,
                            &self.text.caption,
                            rect(46.0, y, right, y + 18.0),
                            &palette.secondary,
                        );
                    }
                }
            }
            RowKind::Entry(MenuEntry::Item {
                text,
                glyph,
                checked,
                radio,
                switch,
                enabled,
                default,
                ..
            }) => {
                let color = if *enabled {
                    &palette.text
                } else {
                    &palette.disabled
                };
                if *radio && *checked {
                    self.glyph(Glyph::Check, &self.text.icon, icon_area, &palette.accent);
                } else if let Some(glyph) = glyph {
                    self.glyph(
                        *glyph,
                        &self.text.icon,
                        icon_area,
                        if *enabled {
                            &palette.text
                        } else {
                            &palette.disabled
                        },
                    );
                }
                let format = if *default || (*radio && *checked) {
                    &self.text.strong
                } else {
                    &self.text.body
                };
                let label_right = if *switch { WIDTH - 72.0 } else { WIDTH - 16.0 };
                self.text(
                    text,
                    format,
                    rect(label_left, top, label_right, bottom),
                    color,
                );
                if *switch {
                    self.switch(*checked, *enabled, top + height / 2.0);
                }
            }
            RowKind::Entry(MenuEntry::Submenu {
                text,
                glyph,
                detail,
                ..
            }) => {
                if let Some(glyph) = glyph {
                    self.glyph(*glyph, &self.text.icon, icon_area, &palette.text);
                }
                self.text(
                    text,
                    &self.text.body,
                    rect(label_left, top, 120.0, bottom),
                    &palette.text,
                );
                if let Some(detail) = detail {
                    self.text(
                        detail,
                        &self.text.detail,
                        rect(120.0, top, WIDTH - 40.0, bottom),
                        &palette.secondary,
                    );
                }
                self.glyph(
                    Glyph::Chevron,
                    &self.text.small_icon,
                    rect(WIDTH - 34.0, top, WIDTH - 16.0, bottom),
                    &palette.secondary,
                );
            }
        }
    }

    /// A WinUI toggle switch: 40 × 20, accent fill when on.
    fn switch(&self, on: bool, enabled: bool, middle: f32) {
        let palette = self.palette;
        let right = WIDTH - 16.0;
        let track = rect(right - 40.0, middle - 10.0, right, middle + 10.0);
        let knob_x = if on { right - 10.0 } else { right - 30.0 };
        // SAFETY: draws inside the frame begun in `paint`.
        unsafe {
            if on {
                let fill = if enabled {
                    &palette.accent
                } else {
                    &palette.disabled
                };
                self.fill(track, 10.0, fill);
                if let Some(knob) = self.brush(&palette.on_accent) {
                    let ellipse = D2D1_ELLIPSE {
                        point: Vector2 {
                            X: knob_x,
                            Y: middle,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    self.target.FillEllipse(&ellipse, &knob);
                }
            } else if let Some(stroke) = self.brush(if enabled {
                &palette.switch_off
            } else {
                &palette.disabled
            }) {
                let outline = rect(
                    track.left + 0.5,
                    track.top + 0.5,
                    track.right - 0.5,
                    track.bottom - 0.5,
                );
                self.target.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: outline,
                        radiusX: 9.5,
                        radiusY: 9.5,
                    },
                    &stroke,
                    1.0,
                    None,
                );
                let ellipse = D2D1_ELLIPSE {
                    point: Vector2 {
                        X: knob_x,
                        Y: middle,
                    },
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                self.target.FillEllipse(&ellipse, &stroke);
            }
        }
    }
}

fn point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

/// Runs an action after the flyout has closed, so a window it opens gets focus.
fn finish(event: Option<TrayEvent>) {
    if let Some(event) = event {
        close();
        emit(event);
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            if with_flyout(Flyout::paint).is_none() {
                // SAFETY: nothing to draw for a window that is closing.
                unsafe {
                    let _ = ValidateRect(Some(window), None);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (_, y) = point(lparam);
            with_flyout(|flyout| {
                if !flyout.tracking {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    // SAFETY: asks for WM_MOUSELEAVE on this window.
                    flyout.tracking = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                }
                let hover = flyout.row_at(y);
                if hover != flyout.hover {
                    flyout.hover = hover;
                    flyout.invalidate();
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_flyout(|flyout| {
                flyout.tracking = false;
                flyout.hover = None;
                flyout.pressed = None;
                flyout.invalidate();
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (_, y) = point(lparam);
            with_flyout(|flyout| {
                flyout.pressed = flyout.row_at(y);
                flyout.invalidate();
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (_, y) = point(lparam);
            let event = with_flyout(|flyout| {
                let row = flyout.row_at(y);
                let pressed = flyout.pressed.take();
                flyout.invalidate();
                match row {
                    Some(index) if pressed == Some(index) => flyout.activate(index),
                    _ => None,
                }
            })
            .flatten();
            finish(event);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
            with_flyout(|flyout| {
                flyout.scroll -= delta / 120.0 * ROW;
                flyout.place();
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            let event = with_flyout(|flyout| {
                let on_submenu = flyout
                    .hover
                    .and_then(|index| flyout.rows.get(index))
                    .is_some_and(|row| {
                        matches!(row.kind, RowKind::Entry(MenuEntry::Submenu { .. }))
                    });
                match key {
                    k if k == VK_ESCAPE.0 || k == VK_LEFT.0 => {
                        if flyout.page.is_some() {
                            flyout.navigate(None);
                            None
                        } else if k == VK_ESCAPE.0 {
                            Some(None)
                        } else {
                            None
                        }
                    }
                    k if k == VK_DOWN.0 => {
                        flyout.step(true);
                        None
                    }
                    k if k == VK_UP.0 => {
                        flyout.step(false);
                        None
                    }
                    k if k == VK_RETURN.0 || k == VK_SPACE.0 || (k == VK_RIGHT.0 && on_submenu) => {
                        flyout
                            .hover
                            .and_then(|index| flyout.activate(index))
                            .map(Some)
                    }
                    _ => None,
                }
            })
            .flatten();
            match event {
                Some(Some(event)) => finish(Some(event)),
                Some(None) => close(),
                None => {}
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            // Like the system flyouts: clicking anywhere else closes it.
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let owner = with_flyout(|flyout| flyout.owner);
                if owner.is_some() {
                    // Closing from inside activation would destroy the window
                    // under the message; post it to the owner instead.
                    // SAFETY: posts to the tray window on this thread.
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                            owner,
                            super::WM_TRAY_CLOSE_FLYOUT,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
            LRESULT(0)
        }
        // No visible frame, and no resizing from its edges.
        WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_DESTROY => LRESULT(0),
        // SAFETY: default handling for everything else.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}
