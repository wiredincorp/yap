use gpui::{Hsla, Rgba, Window, WindowBackgroundAppearance, rgba};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;

use crate::themes::{self, Layer, Theme};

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

/// The colours of a theme as the window is drawn with them.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub mode: ThemeMode,
    pub window_bg: Hsla,
    pub title_bg: Hsla,
    pub card_bg: Hsla,
    pub card_selected_bg: Hsla,
    pub track_bg: Hsla,
    /// Behind graphs and waveforms.
    pub screen_bg: Hsla,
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
    /// The bodies of knobs and faders.
    pub dial: Hsla,
    pub cap: Hsla,
    pub amber: Hsla,
    pub red: Hsla,
    bands: [Hsla; 8],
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

fn hex_of((r, g, b): (f32, f32, f32)) -> u32 {
    let part = |c: f32| (c * 255.0).round() as u32;
    (part(r) << 16) | (part(g) << 8) | part(b)
}

/// yap's window and dialogs with a tint over them, without alpha.
pub fn tinted_window(light: bool, tint: Tint) -> (u32, u32) {
    let base = if light {
        (244.0 / 255.0, 245.0 / 255.0, 247.0 / 255.0)
    } else {
        (15.0 / 255.0, 17.0 / 255.0, 20.0 / 255.0)
    };
    let strength = tint.strength.clamp(0.0, 1.0);
    let window = blend_rgb(base, deep_tint(tint.rgb, light), strength * 0.85);
    let dialog = blend_rgb(window, (1.0, 1.0, 1.0), if light { 0.65 } else { 0.05 });
    (hex_of(window), hex_of(dialog))
}

impl Palette {
    /// `tint` is how strong the tint of yap's own theme is; any other theme
    /// keeps more of its colour over what is behind the window.
    pub fn build(theme: &Theme, backdrop: BackdropKind, tint: Option<f32>) -> Self {
        let color = |layer: Layer| -> Hsla { rgba(theme.colors.get(layer)).into() };
        // Lower lets more of the desktop through.
        let shows = match (backdrop, tint) {
            (BackdropKind::Solid, _) => 1.0,
            (BackdropKind::Mica, Some(_)) => 0.80,
            (BackdropKind::MicaAlt, Some(_)) => 0.66,
            (BackdropKind::Acrylic, Some(strength)) => 0.42 + 0.22 * strength.clamp(0.0, 1.0),
            (BackdropKind::Mica, None) => 0.90,
            (BackdropKind::MicaAlt, None) => 0.80,
            (BackdropKind::Acrylic, None) => 0.66,
        };
        let mut window_bg = color(Layer::Window);
        // Nothing is behind a solid window to show through.
        window_bg.a = if backdrop == BackdropKind::Solid {
            1.0
        } else {
            window_bg.a * shows
        };
        let through = |layer: Layer| {
            let color = color(layer);
            color.opacity(shows)
        };
        // Menus lie over other things, which must not be read through them.
        let mut dialog_bg = color(Layer::Dialog);
        dialog_bg.a = 1.0;
        let first = Layer::Band1 as usize;
        // A display is solid: what is behind the window would show between
        // its segments.
        let raw = |layer: Layer| theme.colors.get(layer);
        let card = themes::over(raw(Layer::Card), raw(Layer::Window) >> 8);
        let screen = themes::over(raw(Layer::Screen), card);
        let screen_bg = rgba((screen << 8) | 0xFF).into();
        Self {
            mode: if theme.light {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            window_bg,
            title_bg: through(Layer::TitleBar),
            card_bg: color(Layer::Card),
            card_selected_bg: color(Layer::CardSelected),
            track_bg: color(Layer::Well),
            screen_bg,
            button_bg: color(Layer::Button),
            button_hover_bg: color(Layer::ButtonHover),
            quiet_hover_bg: color(Layer::Hover),
            accent: color(Layer::Accent),
            on_accent: color(Layer::OnAccent),
            monitor: color(Layer::Monitor),
            warm: color(Layer::Warm),
            on_warm: color(Layer::OnWarm),
            text_primary: color(Layer::Text),
            text_secondary: color(Layer::TextSoft),
            text_tertiary: color(Layer::TextFaint),
            footer_bg: if tint.is_some() {
                color(Layer::Footer)
            } else {
                through(Layer::Footer)
            },
            dialog_bg,
            scrim_bg: color(Layer::Scrim),
            rail: color(Layer::Rail),
            dial: color(Layer::Dial),
            cap: color(Layer::Cap),
            amber: color(Layer::Amber),
            red: color(Layer::Red),
            bands: std::array::from_fn(|i| rgba(theme.colors.0[first + i]).into()),
        }
    }

    /// What reads on `color`: near black or white.
    pub fn ink_on(&self, color: Hsla) -> Hsla {
        let ink = if themes::is_dark(u32::from(Rgba::from(color)) >> 8) {
            0xFFFFFFFF
        } else {
            0x101214FF
        };
        rgba(ink).into()
    }

    /// The colour of an EQ band.
    pub fn band(&self, index: usize) -> Hsla {
        self.bands[index % self.bands.len()]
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
