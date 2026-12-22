use gpui::{Hsla, Rgba, Window, WindowBackgroundAppearance, rgba};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackdropKind {
    Solid,
    Mica,
    MicaAlt,
    Acrylic,
}

impl BackdropKind {
    pub const ALL: [Self; 4] = [Self::Solid, Self::Mica, Self::MicaAlt, Self::Acrylic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Mica => "Mica",
            Self::MicaAlt => "Mica Alt",
            Self::Acrylic => "Acrylic",
        }
    }

    pub fn from_label(label: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.label() == label)
            .unwrap_or(Self::Mica)
    }

    pub fn to_gpui(self) -> WindowBackgroundAppearance {
        match self {
            Self::Solid => WindowBackgroundAppearance::Opaque,
            Self::Mica => WindowBackgroundAppearance::MicaBackdrop,
            Self::MicaAlt => WindowBackgroundAppearance::MicaAltBackdrop,
            // `apply_window_backdrop` then asks Windows for its own acrylic.
            Self::Acrylic => WindowBackgroundAppearance::MicaBackdrop,
        }
    }
}

/// Tint swatches in Settings: name and colour.
pub const TINTS: [(&str, u32); 8] = [
    ("Graphite", 0x59636B),
    ("Blue", 0x2F6FDE),
    ("Teal", 0x0E9AA7),
    ("Green", 0x4C9A2A),
    ("Amber", 0xC98A1B),
    ("Coral", 0xD9573F),
    ("Rose", 0xD0498F),
    ("Violet", 0x7C5CE0),
];

/// The window colour's tint: a colour and how strongly it shows, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    pub rgb: u32,
    pub strength: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub mode: ThemeMode,
    pub window_bg: Hsla,
    pub card_bg: Hsla,
    pub card_selected_bg: Hsla,
    pub track_bg: Hsla,
    pub button_bg: Hsla,
    pub button_hover_bg: Hsla,
    pub quiet_hover_bg: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub monitor: Hsla,
    pub warm: Hsla,
    pub on_warm: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_tertiary: Hsla,
    pub footer_bg: Hsla,
    pub dialog_bg: Hsla,
    pub scrim_bg: Hsla,
    /// The unlit part of meters, sliders, knobs and switches.
    pub rail: Hsla,
    pub amber: Hsla,
    pub red: Hsla,
}

fn hex_rgba(rgb: u32, alpha: u8) -> Hsla {
    rgba((rgb << 8) | u32::from(alpha)).into()
}

fn deep_tint(rgb_hex: u32, light: bool) -> (f32, f32, f32) {
    let r = ((rgb_hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb_hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb_hex & 0xFF) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) * 0.5;
    let s = if delta == 0.0 {
        0.0
    } else {
        (delta / (1.0 - (2.0 * l - 1.0).abs())).min(1.0)
    };
    let mut h = if delta == 0.0 {
        0.0
    } else if (max - r).abs() < f32::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    if h < 0.0 {
        h += 6.0;
    }
    let target_l: f32 = if light { 0.89 } else { 0.19 };
    let c = (1.0 - (2.0 * target_l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (rr, gg, bb) = match h {
        h if h < 1.0 => (c, x, 0.0),
        h if h < 2.0 => (x, c, 0.0),
        h if h < 3.0 => (0.0, c, x),
        h if h < 4.0 => (0.0, x, c),
        h if h < 5.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = target_l - c * 0.5;
    (
        (rr + m).clamp(0.0, 1.0),
        (gg + m).clamp(0.0, 1.0),
        (bb + m).clamp(0.0, 1.0),
    )
}

fn blend_rgb(a: (f32, f32, f32), b: (f32, f32, f32), t: f32) -> (f32, f32, f32) {
    let t = t.clamp(0.0, 1.0);
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

impl Palette {
    pub fn build(mode: ThemeMode, backdrop: BackdropKind, tint: Tint) -> Self {
        let light = mode == ThemeMode::Light;
        let acrylic = backdrop == BackdropKind::Acrylic;
        let base = if light {
            (244.0 / 255.0, 245.0 / 255.0, 247.0 / 255.0)
        } else {
            (15.0 / 255.0, 17.0 / 255.0, 20.0 / 255.0)
        };
        let strength = tint.strength.clamp(0.0, 1.0);
        let blended = blend_rgb(base, deep_tint(tint.rgb, light), strength * 0.85);
        // Lower lets more of the desktop through.
        let bg_alpha = match backdrop {
            BackdropKind::Solid => 1.0,
            BackdropKind::Mica => 0.80,
            BackdropKind::MicaAlt => 0.66,
            BackdropKind::Acrylic => 0.42 + 0.22 * strength,
        };

        let window_bg: Hsla = Rgba {
            r: blended.0,
            g: blended.1,
            b: blended.2,
            a: bg_alpha,
        }
        .into();

        let dialog_rgb = blend_rgb(blended, (1.0, 1.0, 1.0), if light { 0.65 } else { 0.05 });
        let dialog_bg: Hsla = Rgba {
            r: dialog_rgb.0,
            g: dialog_rgb.1,
            b: dialog_rgb.2,
            a: 1.0,
        }
        .into();

        if light {
            Self {
                mode,
                window_bg,
                card_bg: hex_rgba(0xFFFFFF, if acrylic { 0x99 } else { 0xD8 }),
                card_selected_bg: hex_rgba(0xFFFFFF, 0xFF),
                track_bg: hex_rgba(0x0F172A, 0x0E),
                button_bg: hex_rgba(0x0F172A, 0x10),
                button_hover_bg: hex_rgba(0x0F172A, 0x1C),
                quiet_hover_bg: hex_rgba(0x0F172A, 0x0D),
                accent: hex_rgba(0x2F6E00, 0xFF),
                on_accent: hex_rgba(0xFFFFFF, 0xFF),
                monitor: hex_rgba(0x0284C7, 0xFF),
                warm: hex_rgba(0xE05526, 0xFF),
                on_warm: hex_rgba(0xFFFFFF, 0xFF),
                text_primary: hex_rgba(0x111418, 0xFF),
                text_secondary: hex_rgba(0x525B66, 0xFF),
                text_tertiary: hex_rgba(0x68717D, 0xFF),
                footer_bg: hex_rgba(0xFFFFFF, if acrylic { 0x68 } else { 0xBA }),
                dialog_bg,
                scrim_bg: hex_rgba(0x090C10, 0x52),
                rail: hex_rgba(0x0F172A, 0x1F),
                amber: hex_rgba(0xC77700, 0xFF),
                red: hex_rgba(0xD32F2F, 0xFF),
            }
        } else {
            Self {
                mode,
                window_bg,
                card_bg: hex_rgba(0xFFFFFF, if acrylic { 0x12 } else { 0x0E }),
                card_selected_bg: hex_rgba(0xFFFFFF, 0x20),
                track_bg: hex_rgba(0x000000, 0x33),
                button_bg: hex_rgba(0xFFFFFF, 0x16),
                button_hover_bg: hex_rgba(0xFFFFFF, 0x26),
                quiet_hover_bg: hex_rgba(0xFFFFFF, 0x12),
                accent: hex_rgba(0xB2FF1A, 0xFF),
                on_accent: hex_rgba(0x0C1400, 0xFF),
                monitor: hex_rgba(0x5CE1FF, 0xFF),
                warm: hex_rgba(0xFF6E40, 0xFF),
                on_warm: hex_rgba(0x140A06, 0xFF),
                text_primary: hex_rgba(0xF4F6F8, 0xFF),
                text_secondary: hex_rgba(0xB4BCC7, 0xFF),
                text_tertiary: hex_rgba(0x8C95A1, 0xFF),
                footer_bg: hex_rgba(0x000000, 0x38),
                dialog_bg,
                scrim_bg: hex_rgba(0x050709, 0x9E),
                rail: hex_rgba(0xFFFFFF, 0x24),
                amber: hex_rgba(0xFFB52E, 0xFF),
                red: hex_rgba(0xFF5252, 0xFF),
            }
        }
    }
}

pub fn window_hwnd(window: &Window) -> Option<isize> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

pub fn apply_window_backdrop(window: &Window, mode: ThemeMode, backdrop: BackdropKind) {
    window.set_background_appearance(backdrop.to_gpui());
    if let Some(raw_hwnd) = window_hwnd(window) {
        let dark: u32 = u32::from(mode == ThemeMode::Dark);
        // SAFETY: Valid Win32 HWND belonging to this window; setting DWM dark mode flag.
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(raw_hwnd as *mut _),
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of::<u32>() as u32,
            );
            // GPUI has no name for Windows 11's own acrylic (3), and leaves the
            // last backdrop in place when it turns solid (1: none).
            if matches!(backdrop, BackdropKind::Acrylic | BackdropKind::Solid) {
                let kind: i32 = if backdrop == BackdropKind::Acrylic {
                    3
                } else {
                    1
                };
                let _ = DwmSetWindowAttribute(
                    HWND(raw_hwnd as *mut _),
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&raw const kind).cast(),
                    size_of::<i32>() as u32,
                );
            }
        }
    }
}

/// Takes the keyboard back from an embedded plugin, so typing arrives here.
pub fn take_keyboard(window: &Window) {
    if let Some(hwnd) = window_hwnd(window) {
        // SAFETY: focuses our own window from its own thread.
        unsafe {
            let _ = SetFocus(Some(HWND(hwnd as *mut _)));
        }
    }
}
