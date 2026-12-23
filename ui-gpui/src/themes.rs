//! Themes: a colour for every layer of the window. Some come with yap, the
//! rest are files in `%APPDATA%\MicChain\themes`: made in the theme editor,
//! imported from yap, VS Code or T3 Code, or installed from Open VSX.

use std::fs;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::store::{data_folder, new_id, write_theme_file};
use crate::theme::{BackdropKind, Tint, tinted_window};

/// What of the window a colour is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    Window,
    TitleBar,
    Footer,
    Card,
    CardSelected,
    Well,
    Screen,
    Dialog,
    Scrim,
    Button,
    ButtonHover,
    Hover,
    Rail,
    Dial,
    Cap,
    Text,
    TextSoft,
    TextFaint,
    Accent,
    OnAccent,
    Monitor,
    Warm,
    OnWarm,
    Amber,
    Red,
    Band1,
    Band2,
    Band3,
    Band4,
    Band5,
    Band6,
    Band7,
    Band8,
}

pub struct LayerInfo {
    pub layer: Layer,
    pub group: &'static str,
    /// Its name in a theme's file.
    pub key: &'static str,
    pub name: &'static str,
}

const fn layer(
    layer: Layer,
    group: &'static str,
    key: &'static str,
    name: &'static str,
) -> LayerInfo {
    LayerInfo {
        layer,
        group,
        key,
        name,
    }
}

pub const COUNT: usize = 33;

/// Every layer, in the order of [`Layer`].
pub const LAYERS: [LayerInfo; COUNT] = [
    layer(Layer::Window, "Surfaces", "window", "Window"),
    layer(Layer::TitleBar, "Surfaces", "titleBar", "Title bar"),
    layer(Layer::Footer, "Surfaces", "footer", "Footer"),
    layer(Layer::Card, "Surfaces", "card", "Cards and strips"),
    layer(
        Layer::CardSelected,
        "Surfaces",
        "cardSelected",
        "Selected card",
    ),
    layer(Layer::Well, "Surfaces", "well", "Wells behind choices"),
    layer(Layer::Screen, "Surfaces", "screen", "Displays"),
    layer(Layer::Dialog, "Surfaces", "dialog", "Menus and dialogs"),
    layer(Layer::Scrim, "Surfaces", "scrim", "Behind dialogs"),
    layer(Layer::Button, "Controls", "button", "Buttons"),
    layer(
        Layer::ButtonHover,
        "Controls",
        "buttonHover",
        "Buttons, pointed at",
    ),
    layer(Layer::Hover, "Controls", "hover", "Rows, pointed at"),
    layer(Layer::Rail, "Controls", "rail", "Rails and meters, unlit"),
    layer(Layer::Dial, "Controls", "dial", "Knobs"),
    layer(Layer::Cap, "Controls", "cap", "Fader caps"),
    layer(Layer::Text, "Text", "text", "Text"),
    layer(Layer::TextSoft, "Text", "textSoft", "Second line"),
    layer(Layer::TextFaint, "Text", "textFaint", "Hints and scales"),
    layer(Layer::Accent, "Colours", "accent", "Accent"),
    layer(Layer::OnAccent, "Colours", "onAccent", "Text on accent"),
    layer(Layer::Monitor, "Colours", "monitor", "What you hear"),
    layer(Layer::Warm, "Colours", "mute", "Mute"),
    layer(Layer::OnWarm, "Colours", "onMute", "Text on mute"),
    layer(Layer::Amber, "Colours", "warning", "Loud and warnings"),
    layer(
        Layer::Red,
        "Colours",
        "danger",
        "Too loud, delete and errors",
    ),
    layer(Layer::Band1, "EQ bands", "band1", "Band 1 and 9"),
    layer(Layer::Band2, "EQ bands", "band2", "Band 2 and 10"),
    layer(Layer::Band3, "EQ bands", "band3", "Band 3 and 11"),
    layer(Layer::Band4, "EQ bands", "band4", "Band 4 and 12"),
    layer(Layer::Band5, "EQ bands", "band5", "Band 5 and 13"),
    layer(Layer::Band6, "EQ bands", "band6", "Band 6 and 14"),
    layer(Layer::Band7, "EQ bands", "band7", "Band 7 and 15"),
    layer(Layer::Band8, "EQ bands", "band8", "Band 8 and 16"),
];

/// A colour for each layer, as 0xRRGGBBAA.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors(pub [u32; COUNT]);

impl Colors {
    pub fn get(&self, layer: Layer) -> u32 {
        self.0[layer as usize]
    }

    pub fn set(&mut self, layer: Layer, color: u32) {
        self.0[layer as usize] = color;
    }
}

// ---- Colour arithmetic ----

type Rgb = [f32; 3];

fn rgb_of(hex: u32) -> Rgb {
    [16, 8, 0].map(|shift| ((hex >> shift) & 0xFF) as f32 / 255.0)
}

fn hex_of(rgb: Rgb) -> u32 {
    rgb.iter().fold(0, |hex, part| {
        (hex << 8) | (part.clamp(0.0, 1.0) * 255.0).round() as u32
    })
}

/// `a` with `share` of it replaced by `b`; both without alpha.
fn mix(a: u32, b: u32, share: f32) -> u32 {
    let (a, b) = (rgb_of(a), rgb_of(b));
    hex_of(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * share))
}

/// What a colour with alpha looks like on `under`, without alpha.
pub fn over(color: u32, under: u32) -> u32 {
    mix(under, color >> 8, (color & 0xFF) as f32 / 255.0)
}

fn luminance(hex: u32) -> f32 {
    let [r, g, b] = rgb_of(hex).map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// How far apart two colours are to the eye, 1 to 21, as WCAG measures it.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Whether light text reads better on it than dark text.
pub fn is_dark(hex: u32) -> bool {
    contrast(hex, 0xFFFFFF) > contrast(hex, 0x000000)
}

/// `color`, moved away from `on` as far as it takes to be read there.
fn readable(color: u32, on: u32, least: f32) -> u32 {
    let end = if is_dark(on) { 0xFFFFFF } else { 0x000000 };
    (0..=20)
        .map(|step| mix(color, end, step as f32 / 20.0))
        .find(|color| contrast(*color, on) >= least)
        .unwrap_or(end)
}

/// Text for a filled button: `dark` or white, whichever reads better.
fn ink_on(fill: u32, dark: u32) -> u32 {
    let dark = if contrast(dark, fill) >= 4.5 {
        dark
    } else {
        0x000000
    };
    if contrast(dark, fill) >= contrast(0xFFFFFF, fill) {
        dark
    } else {
        0xFFFFFF
    }
}

/// Hue in turns, saturation and brightness, each 0 to 1.
pub fn to_hsv(hex: u32) -> [f32; 3] {
    let [r, g, b] = rgb_of(hex);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    let saturation = if max == 0.0 { 0.0 } else { delta / max };
    [hue / 6.0, saturation, max]
}

pub fn from_hsv([h, s, v]: [f32; 3]) -> u32 {
    let part = |n: f32| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    hex_of([part(5.0), part(3.0), part(1.0)])
}

/// Reads "#1af", "1a2b3c" or "#1a2b3cff" as 0xRRGGBBAA.
pub fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#');
    if !hex.is_ascii() {
        return None;
    }
    let number = u32::from_str_radix(hex, 16).ok()?;
    let wide = |digits: u32| {
        (0..digits).fold(0, |all, at| {
            all | ((((number >> (4 * at)) & 0xF) * 0x11) << (8 * at))
        })
    };
    match hex.len() {
        3 => Some((wide(3) << 8) | 0xFF),
        4 => Some(wide(4)),
        6 => Some((number << 8) | 0xFF),
        8 => Some(number),
        _ => None,
    }
}

/// "#1A2B3C", with its alpha behind it when it has one.
pub fn write_color(color: u32) -> String {
    if color & 0xFF == 0xFF {
        format!("#{:06X}", color >> 8)
    } else {
        format!("#{color:08X}")
    }
}

// ---- Themes ----

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub light: bool,
    pub colors: Colors,
    /// Whether it comes with yap, and so can't be changed itself.
    pub built_in: bool,
    /// Where it was installed from; themes of one extension share it.
    pub source: Option<String>,
}

/// Who made the palettes that come with yap; the themes not listed are its own.
const HOMES: [(&str, &str); 10] = [
    ("catppuccin", "https://github.com/catppuccin/catppuccin"),
    ("dracula", "https://github.com/dracula/dracula-theme"),
    ("github", "https://github.com/primer/github-vscode-theme"),
    ("gruvbox", "https://github.com/morhetz/gruvbox"),
    ("monokai", "https://monokai.pro"),
    ("nord", "https://github.com/nordtheme/nord"),
    ("one-dark", "https://github.com/atom/one-dark-syntax"),
    ("rose-pine", "https://github.com/rose-pine/rose-pine-theme"),
    ("solarized", "https://github.com/altercation/solarized"),
    (
        "tokyo",
        "https://github.com/tokyo-night/tokyo-night-vscode-theme",
    ),
];

impl Theme {
    /// The page of the people who made it.
    pub fn home(&self) -> Option<String> {
        if self.built_in {
            let home = HOMES.iter().find(|(id, _)| self.id.starts_with(id));
            return home.map(|(_, page)| (*page).to_owned());
        }
        // Files name their source themselves, so only these are links.
        let source = self.source.as_ref()?;
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
        (source.starts_with("open-vsx.org/extension/") && source.chars().all(plain))
            .then(|| format!("https://{source}"))
    }
}

/// The few colours a theme is known by; the others follow from them.
struct Seed {
    id: &'static str,
    name: &'static str,
    light: bool,
    canvas: u32,
    panel: u32,
    ink: u32,
    soft: u32,
    accent: u32,
    /// Red, orange, yellow, green, teal, blue, purple and pink.
    hues: [u32; 8],
}

impl Seed {
    fn colors(&self) -> Colors {
        let canvas = self.canvas;
        let solid = |rgb: u32| (rgb << 8) | 0xFF;
        let film = |rgb: u32, alpha: f32| (rgb << 8) | (alpha * 255.0).round() as u32;
        // Cards of a white window can only be darker than it.
        let white = self.light && luminance(canvas) > 0.93;
        let ink = readable(self.ink, canvas, 7.0);
        let soft = readable(self.soft, canvas, 4.5);
        let [red, orange, yellow, green, teal, blue, purple, pink] = self.hues;
        let accent = readable(self.accent, canvas, if self.light { 2.6 } else { 3.0 });
        let dark = if self.light { ink } else { mix(canvas, 0, 0.4) };
        let mut colors = Colors([0; COUNT]);
        let mut set = |layer: Layer, color: u32| colors.set(layer, color);
        set(Layer::Window, solid(canvas));
        set(Layer::TitleBar, film(self.panel, 0.0));
        set(Layer::Footer, solid(self.panel));
        if self.light && !white {
            set(Layer::Card, film(0xFFFFFF, 0.62));
            set(Layer::CardSelected, solid(0xFFFFFF));
        } else if self.light {
            set(Layer::Card, film(ink, 0.045));
            set(Layer::CardSelected, film(ink, 0.10));
        } else {
            set(Layer::Card, film(ink, 0.055));
            set(Layer::CardSelected, film(ink, 0.13));
        }
        let well = if self.light {
            film(ink, 0.06)
        } else {
            film(0, 0.22)
        };
        set(Layer::Well, well);
        set(Layer::Screen, well);
        let raised = if self.light {
            mix(canvas, 0xFFFFFF, 0.65)
        } else {
            mix(canvas, ink, 0.07)
        };
        set(Layer::Dialog, solid(raised));
        let behind = if self.light { 0.34 } else { 0.62 };
        set(Layer::Scrim, film(mix(canvas, 0, 0.85), behind));
        set(
            Layer::Button,
            film(ink, if self.light { 0.07 } else { 0.09 }),
        );
        set(Layer::ButtonHover, film(ink, 0.15));
        set(Layer::Hover, film(ink, 0.07));
        set(Layer::Rail, film(ink, 0.14));
        let (dial, cap) = if self.light {
            (solid(0xFFFFFF), solid(0xFFFFFF))
        } else {
            (film(0, 0.25), solid(mix(canvas, ink, 0.32)))
        };
        set(Layer::Dial, dial);
        set(Layer::Cap, cap);
        set(Layer::Text, solid(ink));
        set(Layer::TextSoft, solid(soft));
        let faint = readable(mix(soft, canvas, 0.2), canvas, 3.6);
        set(Layer::TextFaint, solid(faint));
        set(Layer::Accent, solid(accent));
        set(Layer::OnAccent, solid(ink_on(accent, dark)));
        let monitor = if contrast(teal, accent) > 1.15 {
            teal
        } else {
            blue
        };
        set(Layer::Monitor, solid(monitor));
        set(Layer::Warm, solid(orange));
        set(Layer::OnWarm, solid(ink_on(orange, dark)));
        set(Layer::Amber, solid(readable(yellow, canvas, 2.2)));
        set(Layer::Red, solid(readable(red, canvas, 3.0)));
        let bands = [red, orange, yellow, green, blue, purple, pink, teal];
        for (index, color) in bands.into_iter().enumerate() {
            colors.0[Layer::Band1 as usize + index] = solid(readable(color, canvas, 1.8));
        }
        colors
    }
}

#[rustfmt::skip]
const PRESETS: [Seed; 20] = [
    Seed { id: "field-dark", name: "Field Night", light: false, canvas: 0x1B1B1A, panel: 0x121211, ink: 0xEDEDE8, soft: 0xB0B0AA, accent: 0xFF5A1F,
        hues: [0xFF5C4D, 0xFF8A3D, 0xFFC23D, 0x5FD08A, 0x45D0C8, 0x6FA0FF, 0xA890FF, 0xFF86C0] },
    Seed { id: "midnight", name: "Midnight", light: false, canvas: 0x000000, panel: 0x000000, ink: 0xF2F2F4, soft: 0xA9A9B2, accent: 0x8AB4FF,
        hues: [0xFF6369, 0xFF9D5C, 0xFFD866, 0x6CE09A, 0x5FE0E0, 0x8AB4FF, 0xB79CFF, 0xFF8AC9] },
    Seed { id: "catppuccin-mocha", name: "Catppuccin Mocha", light: false, canvas: 0x1E1E2E, panel: 0x181825, ink: 0xCDD6F4, soft: 0xA6ADC8, accent: 0xCBA6F7,
        hues: [0xF38BA8, 0xFAB387, 0xF9E2AF, 0xA6E3A1, 0x94E2D5, 0x89B4FA, 0xCBA6F7, 0xF5C2E7] },
    Seed { id: "catppuccin-macchiato", name: "Catppuccin Macchiato", light: false, canvas: 0x24273A, panel: 0x1E2030, ink: 0xCAD3F5, soft: 0xA5ADCB, accent: 0xC6A0F6,
        hues: [0xED8796, 0xF5A97F, 0xEED49F, 0xA6DA95, 0x8BD5CA, 0x8AADF4, 0xC6A0F6, 0xF5BDE6] },
    Seed { id: "dracula", name: "Dracula", light: false, canvas: 0x282A36, panel: 0x21222C, ink: 0xF8F8F2, soft: 0xB3B8D4, accent: 0xBD93F9,
        hues: [0xFF5555, 0xFFB86C, 0xF1FA8C, 0x50FA7B, 0x8BE9FD, 0x7E9CFF, 0xBD93F9, 0xFF79C6] },
    Seed { id: "gruvbox-dark", name: "Gruvbox Dark", light: false, canvas: 0x282828, panel: 0x1D2021, ink: 0xEBDBB2, soft: 0xBDAE93, accent: 0xFABD2F,
        hues: [0xFB4934, 0xFE8019, 0xFABD2F, 0xB8BB26, 0x8EC07C, 0x83A598, 0xB687B0, 0xD3869B] },
    Seed { id: "monokai", name: "Monokai", light: false, canvas: 0x272822, panel: 0x1E1F1C, ink: 0xF8F8F2, soft: 0xBFBFB0, accent: 0xA6E22E,
        hues: [0xF92672, 0xFD971F, 0xE6DB74, 0xA6E22E, 0x66D9EF, 0x6CA8FF, 0xAE81FF, 0xFF87C8] },
    Seed { id: "nord", name: "Nord", light: false, canvas: 0x2E3440, panel: 0x272C36, ink: 0xECEFF4, soft: 0xC2CAD8, accent: 0x88C0D0,
        hues: [0xBF616A, 0xD08770, 0xEBCB8B, 0xA3BE8C, 0x8FBCBB, 0x81A1C1, 0xB48EAD, 0xD3A3C4] },
    Seed { id: "one-dark", name: "One Dark", light: false, canvas: 0x282C34, panel: 0x21252B, ink: 0xD7DAE0, soft: 0xA0A8B7, accent: 0x61AFEF,
        hues: [0xE06C75, 0xD19A66, 0xE5C07B, 0x98C379, 0x56B6C2, 0x61AFEF, 0xC678DD, 0xE38FC4] },
    Seed { id: "rose-pine", name: "Rosé Pine", light: false, canvas: 0x191724, panel: 0x1F1D2E, ink: 0xE0DEF4, soft: 0x908CAA, accent: 0xEBBCBA,
        hues: [0xEB6F92, 0xEA9A97, 0xF6C177, 0x95B1AC, 0x9CCFD8, 0x5BA3C4, 0xC4A7E7, 0xEBBCBA] },
    Seed { id: "solarized-dark", name: "Solarized Dark", light: false, canvas: 0x002B36, panel: 0x01232C, ink: 0xEEE8D5, soft: 0x93A1A1, accent: 0x2AA198,
        hues: [0xDC322F, 0xCB4B16, 0xB58900, 0x859900, 0x2AA198, 0x268BD2, 0x6C71C4, 0xD33682] },
    Seed { id: "tokyo-night", name: "Tokyo Night", light: false, canvas: 0x1A1B26, panel: 0x16161E, ink: 0xC0CAF5, soft: 0x9AA5CE, accent: 0x7AA2F7,
        hues: [0xF7768E, 0xFF9E64, 0xE0AF68, 0x9ECE6A, 0x73DACA, 0x7AA2F7, 0xBB9AF7, 0xF7A8D8] },
    Seed { id: "field-light", name: "Field", light: true, canvas: 0xE3E3DF, panel: 0xD6D6D1, ink: 0x1A1A1A, soft: 0x55554F, accent: 0xF24A00,
        hues: [0xE5352B, 0xFF6A13, 0xE09A00, 0x1FA15A, 0x00958F, 0x2F6BFF, 0x7A5CF0, 0xE5489B] },
    Seed { id: "paper", name: "Paper", light: true, canvas: 0xFFFFFF, panel: 0xF6F6F7, ink: 0x18181B, soft: 0x57575F, accent: 0x18181B,
        hues: [0xE5484D, 0xF76B15, 0xD99A00, 0x2B9A66, 0x0D9B8A, 0x3E63DD, 0x7C5CE0, 0xD6409F] },
    Seed { id: "catppuccin-latte", name: "Catppuccin Latte", light: true, canvas: 0xEFF1F5, panel: 0xE6E9EF, ink: 0x4C4F69, soft: 0x6C6F85, accent: 0x8839EF,
        hues: [0xD20F39, 0xFE640B, 0xDF8E1D, 0x40A02B, 0x179299, 0x1E66F5, 0x8839EF, 0xEA76CB] },
    Seed { id: "github-light", name: "GitHub Light", light: true, canvas: 0xF6F8FA, panel: 0xEAEEF2, ink: 0x1F2328, soft: 0x59636E, accent: 0x0969DA,
        hues: [0xCF222E, 0xBC4C00, 0x9A6700, 0x1A7F37, 0x1B7C83, 0x0969DA, 0x8250DF, 0xBF3989] },
    Seed { id: "gruvbox-light", name: "Gruvbox Light", light: true, canvas: 0xFBF1C7, panel: 0xF2E5BC, ink: 0x3C3836, soft: 0x665C54, accent: 0xAF3A03,
        hues: [0x9D0006, 0xAF3A03, 0xB57614, 0x79740E, 0x427B58, 0x076678, 0x8F3F71, 0xB16286] },
    Seed { id: "rose-pine-dawn", name: "Rosé Pine Dawn", light: true, canvas: 0xFAF4ED, panel: 0xF2E9E1, ink: 0x575279, soft: 0x797593, accent: 0xD7827E,
        hues: [0xB4637A, 0xD7827E, 0xEA9D34, 0x6D8F89, 0x56949F, 0x286983, 0x907AA9, 0xC27A97] },
    Seed { id: "solarized-light", name: "Solarized Light", light: true, canvas: 0xFDF6E3, panel: 0xEEE8D5, ink: 0x073642, soft: 0x586E75, accent: 0x268BD2,
        hues: [0xDC322F, 0xCB4B16, 0xB58900, 0x859900, 0x2AA198, 0x268BD2, 0x6C71C4, 0xD33682] },
    Seed { id: "tokyo-day", name: "Tokyo Day", light: true, canvas: 0xE1E2E7, panel: 0xD0D5E3, ink: 0x343B58, soft: 0x5A638C, accent: 0x2E7DE9,
        hues: [0xF52A65, 0xB15C00, 0x8C6C3E, 0x587539, 0x007197, 0x2E7DE9, 0x9854F1, 0xD0509B] },
];

/// The name of the theme yap has had from the start, which follows the tint.
pub const OWN: &str = "yap";

/// yap's own colours over a tinted window.
pub fn own_theme(light: bool, tint: Tint, backdrop: BackdropKind) -> Theme {
    let acrylic = backdrop == BackdropKind::Acrylic;
    let (window, dialog) = tinted_window(light, tint);
    let pick = |on_light: u32, on_dark: u32| if light { on_light } else { on_dark };
    let mut colors = Colors([0; COUNT]);
    for (layer, color) in [
        (Layer::Window, (window << 8) | 0xFF),
        (Layer::TitleBar, 0),
        (
            Layer::Footer,
            match (light, acrylic) {
                (true, true) => 0xFFFFFF68,
                (true, false) => 0xFFFFFFBA,
                _ => 0x00000038,
            },
        ),
        (
            Layer::Card,
            match (light, acrylic) {
                (true, true) => 0xFFFFFF99,
                (true, false) => 0xFFFFFFD8,
                (false, true) => 0xFFFFFF12,
                (false, false) => 0xFFFFFF0E,
            },
        ),
        (Layer::CardSelected, pick(0xFFFFFFFF, 0xFFFFFF20)),
        (Layer::Well, pick(0x0F172A0E, 0x00000033)),
        (Layer::Screen, pick(0x0F172A0E, 0x00000045)),
        (Layer::Dialog, (dialog << 8) | 0xFF),
        (Layer::Scrim, pick(0x090C1052, 0x0507099E)),
        (Layer::Button, pick(0x0F172A10, 0xFFFFFF16)),
        (Layer::ButtonHover, pick(0x0F172A1C, 0xFFFFFF26)),
        (Layer::Hover, pick(0x0F172A0D, 0xFFFFFF12)),
        (Layer::Rail, pick(0x0F172A1F, 0xFFFFFF24)),
        (Layer::Dial, pick(0xFFFFFFFF, 0x00000040)),
        (Layer::Cap, pick(0xFFFFFFFF, 0x5A5F65FF)),
        (Layer::Text, pick(0x111418FF, 0xF4F6F8FF)),
        (Layer::TextSoft, pick(0x525B66FF, 0xB4BCC7FF)),
        (Layer::TextFaint, pick(0x68717DFF, 0x8C95A1FF)),
        (Layer::Accent, pick(0x2F6E00FF, 0xB2FF1AFF)),
        (Layer::OnAccent, pick(0xFFFFFFFF, 0x0C1400FF)),
        (Layer::Monitor, pick(0x0284C7FF, 0x5CE1FFFF)),
        (Layer::Warm, pick(0xE05526FF, 0xFF6E40FF)),
        (Layer::OnWarm, pick(0xFFFFFFFF, 0x140A06FF)),
        (Layer::Amber, pick(0xC77700FF, 0xFFB52EFF)),
        (Layer::Red, pick(0xD32F2FFF, 0xFF5252FF)),
        (Layer::Band1, 0xFF6B6BFF),
        (Layer::Band2, 0xFFA94DFF),
        (Layer::Band3, pick(0xE8B000FF, 0xFFD43BFF)),
        (Layer::Band4, pick(0x40B857FF, 0x69DB7CFF)),
        (Layer::Band5, 0x4DABF7FF),
        (Layer::Band6, pick(0x9775FAFF, 0xB197FCFF)),
        (Layer::Band7, 0xF783ACFF),
        (Layer::Band8, pick(0x22B8CFFF, 0x66D9E8FF)),
    ] {
        colors.set(layer, color);
    }
    Theme {
        id: OWN.into(),
        name: "yap".into(),
        light,
        colors,
        built_in: true,
        source: None,
    }
}

fn built_in() -> impl Iterator<Item = Theme> {
    PRESETS.iter().map(|seed| Theme {
        id: seed.id.into(),
        name: seed.name.into(),
        light: seed.light,
        colors: seed.colors(),
        built_in: true,
        source: None,
    })
}

// ---- Files ----

/// Keeps a name to one short line.
pub fn tidy_name(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(48).collect();
    if name.is_empty() {
        "My theme".into()
    } else {
        name
    }
}

/// A theme as yap writes it.
pub fn to_json(theme: &Theme) -> Value {
    let colors: Map<String, Value> = LAYERS
        .iter()
        .map(|info| {
            let color = write_color(theme.colors.get(info.layer));
            (info.key.to_owned(), json!(color))
        })
        .collect();
    let mut file = json!({
        "yapTheme": 1,
        "name": theme.name,
        "appearance": if theme.light { "light" } else { "dark" },
        "colors": colors,
    });
    if let Some(source) = &theme.source {
        file["source"] = json!(source);
    }
    file
}

fn new_theme(name: &str, light: bool, colors: Colors, source: Option<String>) -> Theme {
    Theme {
        id: new_id(),
        name: tidy_name(name),
        light,
        colors,
        built_in: false,
        source,
    }
}

/// VS Code's files are JSON with comments and commas too many.
pub fn plain_json(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            plain.push(c);
            if c == '\\' {
                plain.extend(chars.next());
            } else if c == '"' {
                quoted = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('/')) => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                plain.push(' ');
            }
            ('}' | ']', _) => {
                let kept = plain.trim_end().len();
                if plain[..kept].ends_with(',') {
                    plain.truncate(kept - 1);
                }
                plain.push(c);
            }
            _ => {
                quoted = c == '"';
                plain.push(c);
            }
        }
    }
    plain
}

pub fn read_json(text: &str) -> Result<Value, String> {
    serde_json::from_str(&plain_json(text)).map_err(|error| format!("It isn't a theme: {error}"))
}

/// The themes in a file from yap, VS Code or T3 Code; the last can hold a
/// dark and a light one.
pub fn from_file(text: &str, name: &str) -> Result<Vec<Theme>, String> {
    let file = read_json(text)?;
    let named = file["name"].as_str().or(file["label"].as_str());
    let name = named.unwrap_or(name).to_owned();
    if file["yapTheme"].is_number() {
        let light = file["appearance"] == "light";
        let colors = yap_colors(&file["colors"], light);
        let source = file["source"].as_str().map(str::to_owned);
        return Ok(vec![new_theme(&name, light, colors, source)]);
    }
    let whole = if file["appearance"] == "light" {
        "light"
    } else {
        "dark"
    };
    let mut themes: Vec<Theme> = Vec::new();
    for (half, colors) in [
        ("dark", &file["variants"]["dark"]),
        ("light", &file["variants"]["light"]),
        (whole, &file["colors"]),
    ] {
        let light = half == "light";
        if themes.iter().all(|theme| theme.light != light)
            && let Some(colors) = t3_colors(colors, light)
        {
            themes.push(new_theme(&name, light, colors, None));
        }
    }
    if !themes.is_empty() {
        return Ok(themes);
    }
    let (light, colors) = vscode_colors(&file)?;
    Ok(vec![new_theme(&name, light, colors, None)])
}

/// The colours in one of yap's files; what it leaves out is yap's own.
fn yap_colors(given: &Value, light: bool) -> Colors {
    let plain = Tint {
        rgb: 0,
        strength: 0.0,
    };
    let mut colors = own_theme(light, plain, BackdropKind::Solid).colors;
    for info in &LAYERS {
        if let Some(color) = given[info.key].as_str().and_then(parse_color) {
            colors.set(info.layer, color);
        }
    }
    colors
}

const HUES: [u32; 8] = [
    0xFF6B6B, 0xFFA94D, 0xFFD43B, 0x69DB7C, 0x3BC9DB, 0x4DABF7, 0xB197FC, 0xF783AC,
];

/// The colours of a T3 Code theme.
fn t3_colors(given: &Value, light: bool) -> Option<Colors> {
    let canvas = parse_color(given["canvas"].as_str()?)? >> 8;
    let find = |keys: &[&str]| {
        let mut colors = keys.iter().filter_map(|key| given[*key].as_str());
        colors.find_map(parse_color).map(|c| over(c, canvas))
    };
    let ink = find(&["text"]).unwrap_or(if light { 0x111418 } else { 0xF4F6F8 });
    let mut hues = HUES;
    hues[0] = find(&["error"]).unwrap_or(hues[0]);
    hues[2] = find(&["warning"]).unwrap_or(hues[2]);
    hues[5] = find(&["update"]).unwrap_or(hues[5]);
    let mut colors = Seed {
        id: "",
        name: "",
        light,
        canvas,
        panel: find(&["sidebar", "chrome"]).unwrap_or(canvas),
        ink,
        soft: find(&["textMuted", "mutedForeground"]).unwrap_or(mix(ink, canvas, 0.3)),
        accent: find(&["accent", "focus"]).unwrap_or(0x4DABF7),
        hues,
    }
    .colors();
    for (layer, keys) in [
        (Layer::Dialog, ["surfaceOverlay", "surfaceRaised"]),
        (Layer::TitleBar, ["toolbar", "chrome"]),
    ] {
        if let Some(color) = find(&keys).filter(|c| contrast(*c, ink) >= 4.5) {
            colors.set(layer, (color << 8) | 0xFF);
        }
    }
    Some(colors)
}

/// The colours of a VS Code theme, and whether it is a light one.
pub fn vscode_colors(file: &Value) -> Result<(bool, Colors), String> {
    let given = file["colors"]
        .as_object()
        .filter(|colors| !colors.is_empty())
        .ok_or("It has no colours for a window.")?;
    let raw = |key: &str| given.get(key).and_then(Value::as_str).and_then(parse_color);
    let says_light = matches!(file["type"].as_str(), Some("light" | "hcLight"));
    let canvas = ["editor.background", "sideBar.background"]
        .into_iter()
        .find_map(raw)
        .map(|color| color >> 8)
        .unwrap_or(if says_light { 0xFFFFFF } else { 0x1E1E1E });
    let light = !is_dark(canvas);
    let find = |keys: &[&str]| {
        let mut keys = keys.iter();
        keys.find_map(|key| raw(key)).map(|c| over(c, canvas))
    };
    let ink = find(&["foreground", "editor.foreground", "sideBar.foreground"]);
    let ink = ink.unwrap_or(if light { 0x1F2328 } else { 0xD4D4D4 });
    let ansi = |name: &str| {
        let keys = [
            format!("terminal.ansi{name}"),
            format!("terminal.ansiBright{name}"),
        ];
        keys.iter()
            .find_map(|key| raw(key))
            .map(|c| over(c, canvas))
    };
    let mut hues = HUES;
    for (slot, name) in [
        (0, "Red"),
        (2, "Yellow"),
        (3, "Green"),
        (4, "Cyan"),
        (5, "Blue"),
        (6, "Magenta"),
    ] {
        hues[slot] = ansi(name).unwrap_or(hues[slot]);
    }
    hues[1] = mix(hues[0], hues[2], 0.5);
    hues[7] = mix(hues[6], hues[0], 0.4);
    // The first that has a colour of its own.
    let accent = [
        "button.background",
        "activityBarBadge.background",
        "badge.background",
        "progressBar.background",
        "focusBorder",
        "textLink.foreground",
        "editorCursor.foreground",
    ]
    .into_iter()
    .filter_map(|key| find(&[key]))
    .find(|color| to_hsv(*color)[1] > 0.2 && contrast(*color, canvas) > 1.8)
    .or_else(|| ansi("Blue"))
    .unwrap_or(hues[5]);
    let reads = |color: &u32| contrast(*color, ink) >= 4.5;
    let panel = find(&["statusBar.background"])
        .filter(reads)
        .or_else(|| find(&["sideBar.background", "activityBar.background"]).filter(reads));
    let mut colors = Seed {
        id: "",
        name: "",
        light,
        canvas,
        panel: panel.unwrap_or(canvas),
        ink,
        soft: find(&["descriptionForeground", "sideBar.foreground"])
            .unwrap_or(mix(ink, canvas, 0.3)),
        accent,
        hues,
    }
    .colors();
    for (layer, keys) in [
        (
            Layer::TitleBar,
            ["titleBar.activeBackground", "sideBar.background"],
        ),
        (
            Layer::Dialog,
            ["menu.background", "editorWidget.background"],
        ),
    ] {
        if let Some(color) = find(&keys).filter(reads) {
            colors.set(layer, (color << 8) | 0xFF);
        }
    }
    Ok((light, colors))
}

/// The themes there are, and where the user's own are kept.
pub struct Themes {
    pub all: Vec<Theme>,
    /// Off for test runs, which must not touch the user's files.
    persist: bool,
}

pub fn themes_folder() -> PathBuf {
    data_folder().join("themes")
}

impl Themes {
    pub fn load(persist: bool) -> Self {
        let mut own: Vec<Theme> = fs::read_dir(themes_folder())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .filter_map(|path| {
                let id = path.file_stem()?.to_str()?.to_owned();
                let text = fs::read_to_string(&path).ok()?;
                let theme = from_file(&text, &id).ok()?.into_iter().next()?;
                Some(Theme { id, ..theme })
            })
            .collect();
        own.sort_by_key(|theme| theme.name.to_lowercase());
        Self {
            all: built_in().chain(own).collect(),
            persist,
        }
    }

    pub fn find(&self, id: &str) -> Option<&Theme> {
        self.all.iter().find(|theme| theme.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Theme> {
        self.all
            .iter_mut()
            .find(|theme| theme.id == id && !theme.built_in)
    }

    pub fn save(&self, id: &str) {
        if let Some(theme) = self
            .find(id)
            .filter(|theme| self.persist && !theme.built_in)
        {
            let path = themes_folder().join(format!("{id}.json"));
            write_theme_file(path, format!("{:#}", to_json(theme)));
        }
    }

    pub fn add(&mut self, theme: Theme) -> String {
        let id = theme.id.clone();
        self.all.push(theme);
        self.save(&id);
        id
    }

    /// A copy the user can change, under a name no other theme has.
    pub fn copy(&mut self, theme: &Theme) -> String {
        let base = theme.name.trim_end_matches(char::is_numeric).trim();
        let base = base.strip_suffix(" copy").unwrap_or(&theme.name).to_owned();
        let taken = |name: &str| self.all.iter().any(|t| t.name == name);
        let mut name = format!("{base} copy");
        let mut number = 2;
        while taken(&name) {
            name = format!("{base} copy {number}");
            number += 1;
        }
        let copy = new_theme(&name, theme.light, theme.colors, None);
        self.add(copy)
    }

    pub fn remove(&mut self, id: &str) -> Option<Theme> {
        let at = self.all.iter().position(|t| t.id == id && !t.built_in)?;
        if self.persist {
            let _ = fs::remove_file(themes_folder().join(format!("{id}.json")));
        }
        Some(self.all.remove(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(theme: &Theme, layer: Layer) -> u32 {
        theme.colors.get(layer) >> 8
    }

    #[test]
    fn layers_are_listed_in_their_order() {
        for (index, info) in LAYERS.iter().enumerate() {
            assert_eq!(info.layer as usize, index, "{}", info.name);
        }
        let mut keys: Vec<&str> = LAYERS.iter().map(|info| info.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), COUNT);
    }

    #[test]
    fn every_theme_that_comes_with_yap_can_be_read() {
        let tint = Tint {
            rgb: 0x7C5CE0,
            strength: 1.0,
        };
        let own = [true, false].map(|light| own_theme(light, tint, BackdropKind::Solid));
        let mut ids = Vec::new();
        for theme in built_in().chain(own) {
            let window = color(&theme, Layer::Window);
            let on = |layer, under, least: f32| {
                let ratio = contrast(color(&theme, layer), under);
                assert!(ratio >= least, "{} {layer:?}: {ratio}", theme.name);
            };
            assert_eq!(theme.light, !is_dark(window), "{}", theme.name);
            on(Layer::Text, window, 7.0);
            on(Layer::Text, color(&theme, Layer::Dialog), 6.0);
            on(
                Layer::Text,
                over(theme.colors.get(Layer::Footer), window),
                6.0,
            );
            on(Layer::TextSoft, window, 4.4);
            on(Layer::TextFaint, window, 3.5);
            on(Layer::OnAccent, color(&theme, Layer::Accent), 4.4);
            on(Layer::OnWarm, color(&theme, Layer::Warm), 3.5);
            on(Layer::Accent, window, 2.6);
            ids.push(theme.id);
        }
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len() + 1);
    }

    #[test]
    fn a_theme_survives_its_file() {
        let mut theme = built_in().next().unwrap();
        theme.colors.set(Layer::Card, 0x12345678);
        theme.source = Some("Somewhere".into());
        let read = from_file(&to_json(&theme).to_string(), "x").unwrap();
        assert_eq!(read[0].colors, theme.colors);
        assert_eq!((&read[0].name, read[0].light), (&theme.name, theme.light));
        assert_eq!(read[0].source, theme.source);
        // One written by hand needs only what it changes.
        let few = r##"{ "yapTheme": 1, "name": " Mine ", "colors": { "accent": "#f0f" } }"##;
        let few = &from_file(few, "x").unwrap()[0];
        assert_eq!(few.colors.get(Layer::Accent), 0xFF00FFFF);
        assert_eq!(
            (few.name.as_str(), few.colors.get(Layer::Text)),
            ("Mine", 0xF4F6F8FF)
        );
    }

    #[test]
    fn themes_link_to_their_makers() {
        let home = |id: &str| built_in().find(|t| t.id == id).unwrap().home();
        assert_eq!(home("nord").unwrap(), "https://github.com/nordtheme/nord");
        assert_eq!(home("paper"), None);
        let from = |source: &str| {
            let colors = built_in().next().unwrap().colors;
            new_theme("x", false, colors, Some(source.into())).home()
        };
        assert_eq!(
            from("open-vsx.org/extension/a/dusk").unwrap(),
            "https://open-vsx.org/extension/a/dusk"
        );
        assert_eq!(from("evil.example/extension/a"), None);
        assert_eq!(from("open-vsx.org/extension/a?b=c"), None);
    }

    #[test]
    fn reads_vs_code_themes() {
        let text = r##"{
            // A comment, and "quotes" in it
            "name": "Dusk", /* and
            another */ "type": "dark",
            "colors": {
                "editor.background": "#101820",
                "foreground": "#E0E8F0",
                "button.background": "#FF8800", // "https://x"
                "statusBar.background": "#007ACC",
                "sideBar.background": "#0C1218",
                "menu.background": "#1A2430",
                "terminal.ansiRed": "#FF0044",
            },
        }"##;
        let theme = &from_file(text, "file").unwrap()[0];
        assert_eq!((theme.name.as_str(), theme.light), ("Dusk", false));
        assert_eq!(color(theme, Layer::Window), 0x101820);
        assert_eq!(color(theme, Layer::Accent), 0xFF8800);
        // Text can't be read on that status bar.
        assert_eq!(color(theme, Layer::Footer), 0x0C1218);
        assert_eq!(color(theme, Layer::Dialog), 0x1A2430);
        assert!(contrast(color(theme, Layer::OnAccent), 0xFF8800) > 4.5);
        let light = json!({ "type": "light", "colors": { "foreground": "#222222" } });
        assert!(vscode_colors(&light).unwrap().0);
        for bad in ["{}", "[]", "no", r##"{"colors":{}}"##] {
            assert!(from_file(bad, "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_both_halves_of_a_t3_theme() {
        let half = |canvas: &str, text: &str| json!({ "canvas": canvas, "text": text, "accent": "#ff5500" });
        let (light, dark) = (half("#ffffff", "#111111"), half("#101010", "#eeeeee"));
        let file = json!({ "label": "Two", "appearance": "light", "colors": light,
            "variants": { "light": light, "dark": dark } });
        let themes = from_file(&file.to_string(), "x").unwrap();
        let sides: Vec<bool> = themes.iter().map(|t| t.light).collect();
        assert_eq!(sides, [false, true]);
        assert_eq!(themes[1].name, "Two");
        assert_eq!(color(&themes[0], Layer::Window), 0x101010);
    }

    #[test]
    fn colors_are_read_and_written() {
        assert_eq!(parse_color("#1aF"), Some(0x11AAFFFF));
        assert_eq!(parse_color(" 1a2b3c "), Some(0x1A2B3CFF));
        assert_eq!(parse_color("#1a2b3c80"), Some(0x1A2B3C80));
        for bad in ["", "#12", "#12345", "red", "#é1"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        assert_eq!(write_color(0x1A2B3CFF), "#1A2B3C");
        assert_eq!(write_color(0x1A2B3C00), "#1A2B3C00");
        for hex in [0x000000, 0xFFFFFF, 0x7C5CE0, 0xFF5A1F, 0x12AB34, 0x808080] {
            assert_eq!(from_hsv(to_hsv(hex)), hex);
        }
    }

    #[test]
    fn copies_get_names_of_their_own() {
        let mut themes = Themes {
            all: built_in().collect(),
            persist: false,
        };
        let nord = themes.find("nord").unwrap().clone();
        let first = themes.copy(&nord);
        let first = themes.find(&first).unwrap().clone();
        let second = themes.copy(&first);
        assert_eq!(first.name, "Nord copy");
        assert_eq!(themes.find(&second).unwrap().name, "Nord copy 2");
        assert!(themes.find_mut("nord").is_none() && themes.remove("nord").is_none());
        assert!(themes.remove(&second).is_some());
    }
}
