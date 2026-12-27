//! Global hotkeys: they work while another app has the keyboard. Kept in
//! ui.json as "Ctrl+Alt+M" and handed to the engine, which registers and
//! carries them out, so they also work while this window is closed.

use std::time::Instant;

use gpui::{Keystroke, Modifiers, MouseButton, NavigationDirection};
use serde_json::{Value, json};

use crate::app::YapApp;

/// The actions Settings lists: the ui.json key, its title and what it does.
pub const ACTIONS: [(&str, &str, &str); 6] = [
    ("mute", "Mute", "Press to mute, press again to talk."),
    (
        "pushToTalk",
        "Push to talk",
        "Hold to talk. Letting go mutes you.",
    ),
    (
        "monitor",
        "Hear yourself",
        "Turns listening to your own mic on or off.",
    ),
    (
        "bypass",
        "Mic effects",
        "Turns all your mic effects off or back on.",
    ),
    (
        "headphones",
        "Headphone effects",
        "Turns the effects on what you hear on or off.",
    ),
    ("stopSounds", "Stop all sounds", ""),
];

/// The action that plays one sound; the WinUI app's name for it too.
pub fn pad(sound: &str) -> String {
    format!("pad:{sound}")
}

pub fn pad_id(action: &str) -> Option<&str> {
    action.strip_prefix("pad:")
}

const NAMED: [(&str, u32); 28] = [
    ("Num Multiply", 0x6A),
    ("Num Add", 0x6B),
    ("Num Subtract", 0x6D),
    ("Num Decimal", 0x6E),
    ("Num Divide", 0x6F),
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Pause", 0x13),
    ("Space", 0x20),
    ("Page Up", 0x21),
    ("Page Down", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Scroll Lock", 0x91),
    (";", 0xBA),
    ("=", 0xBB),
    (",", 0xBC),
    ("-", 0xBD),
    (".", 0xBE),
    ("/", 0xBF),
    ("`", 0xC0),
];

fn virtual_key(name: &str) -> Option<u32> {
    if let Some((_, key)) = NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Some(*key);
    }
    if let [c] = name.as_bytes()
        && c.is_ascii_alphanumeric()
    {
        return Some(u32::from(c.to_ascii_uppercase()));
    }
    if let Some(digit) = name
        .strip_prefix("Num ")
        .and_then(|d| d.parse::<u32>().ok())
    {
        return (digit <= 9).then_some(0x60 + digit);
    }
    let number: u32 = name.strip_prefix(['F', 'f'])?.parse().ok()?;
    (1..=24).contains(&number).then_some(0x6F + number)
}

/// The hotkey a key press means, or why it cannot be one. `Ok(None)` while
/// only modifiers are down.
pub fn from_keystroke(stroke: &Keystroke) -> Result<Option<String>, &'static str> {
    let key = stroke.key.as_str();
    if key.is_empty()
        || matches!(
            key,
            "control" | "ctrl" | "alt" | "shift" | "platform" | "win" | "capslock"
        )
    {
        return Ok(None);
    }
    let name = match key {
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        _ => {
            let mut chars = key.chars();
            chars
                .next()
                .map(|c| c.to_ascii_uppercase())
                .into_iter()
                .chain(chars)
                .collect()
        }
    };
    with_modifiers(&name, stroke.modifiers).map(Some)
}

fn with_modifiers(name: &str, held: Modifiers) -> Result<String, &'static str> {
    let Some(code) = virtual_key(name) else {
        return Err("yap can't use that key. Try a letter, number or function key.");
    };
    if code == 0x7B {
        return Err("Windows keeps F12 for debuggers. Pick another key.");
    }
    let alone = (0x70..=0x87).contains(&code) || matches!(code, 0x13 | 0x91);
    if !(held.control || held.alt || held.platform || alone) {
        return Err("Add Ctrl, Alt or Win, or that key would stop typing in every app.");
    }
    let mut parts = modifier_names(held);
    parts.push(name);
    Ok(parts.join("+"))
}

/// A hotkey in words, such as "ctrl + alt + m", as yap writes it. The same
/// keys are allowed as when they are pressed.
pub fn from_text(text: &str) -> Result<String, &'static str> {
    let mut held = Modifiers::default();
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = parts.pop().unwrap_or_default();
    for part in parts {
        let down = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => &mut held.control,
            "alt" => &mut held.alt,
            "shift" => &mut held.shift,
            "win" | "windows" => &mut held.platform,
            _ => return Err("Write it like Ctrl+Alt+M."),
        };
        *down = true;
    }
    for (name, button) in [
        ("Mouse 4", NavigationDirection::Back),
        ("Mouse 5", NavigationDirection::Forward),
    ] {
        if key.eq_ignore_ascii_case(name)
            && let Some(keys) = from_mouse(MouseButton::Navigate(button), held)
        {
            return Ok(keys);
        }
    }
    // As a key press names it, so the same keys are the same text.
    let name = match NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(key)) {
        Some((name, _)) => (*name).to_owned(),
        None if key.to_ascii_lowercase().starts_with("num ") => format!("Num {}", &key[4..]),
        None => key.to_ascii_uppercase(),
    };
    with_modifiers(&name, held)
}

/// The hotkey a mouse button means: only the two at the side can be one.
pub fn from_mouse(button: MouseButton, held: Modifiers) -> Option<String> {
    let name = match button {
        MouseButton::Navigate(NavigationDirection::Back) => "Mouse 4",
        MouseButton::Navigate(NavigationDirection::Forward) => "Mouse 5",
        _ => return None,
    };
    let mut parts = modifier_names(held);
    parts.push(name);
    Some(parts.join("+"))
}

/// The modifiers in the order hotkeys are written.
pub fn modifier_names(held: Modifiers) -> Vec<&'static str> {
    [
        (held.control, "Ctrl"),
        (held.alt, "Alt"),
        (held.shift, "Shift"),
        (held.platform, "Win"),
    ]
    .into_iter()
    .filter_map(|(down, name)| down.then_some(name))
    .collect()
}

/// The hotkeys as the engine has them.
pub struct Hotkeys {
    enabled: bool,
    /// What it was last given.
    given: Option<Value>,
    /// The actions whose keys another app has.
    pub refused: Vec<String>,
    /// The one used last, to light it up.
    pub used: Option<(String, Instant)>,
}

impl Hotkeys {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            given: None,
            refused: Vec::new(),
            used: None,
        }
    }

    /// Another engine: it has none yet.
    pub fn forget(&mut self) {
        self.given = None;
        self.refused.clear();
    }
}

impl YapApp {
    pub fn hotkey(&self, action: &str) -> Option<String> {
        self.prefs
            .get("Hotkeys")?
            .get(action)?
            .as_str()
            .map(str::to_owned)
    }

    /// What has a hotkey now: the title of an action or the name of a sound.
    fn hotkey_title(&self, action: &str) -> Option<String> {
        if let Some(id) = pad_id(action) {
            return self.board.clip(id).map(|clip| clip.name.clone());
        }
        let known = ACTIONS.iter().find(|(name, ..)| *name == action)?;
        Some(known.1.to_owned())
    }

    /// Gives an action the keys just pressed for it.
    pub fn capture(&mut self, action: &str, keys: String) {
        self.capturing = None;
        let had = self
            .prefs
            .get("Hotkeys")
            .and_then(Value::as_object)
            .and_then(|all| {
                all.iter()
                    .find(|(name, value)| *name != action && value.as_str() == Some(&keys))
            })
            .and_then(|(name, _)| self.hotkey_title(name));
        if let Some(had) = had {
            self.say(format!("{keys} was on {had}. It moved here."));
        }
        self.set_hotkey(action, Some(keys));
    }

    pub fn set_hotkey(&mut self, action: &str, keys: Option<String>) {
        let mut all = self
            .prefs
            .get("Hotkeys")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        // One key does one thing: the newest wins.
        all.retain(|name, value| name != action && value.as_str() != keys.as_deref());
        if let Some(keys) = keys {
            all.insert(action.to_owned(), json!(keys));
        }
        self.prefs.set("Hotkeys", Value::Object(all));
    }

    /// Keeps the engine's hotkeys the same as ours. It uses them itself, so
    /// they also work while this window is closed. None while a new one is
    /// being pressed, or an old one would act instead.
    pub fn hand_over_hotkeys(&mut self) {
        if !self.hotkeys.enabled {
            return;
        }
        let actions = ACTIONS.iter().filter_map(|(action, ..)| {
            Some(json!({ "action": action, "keys": self.hotkey(action)? }))
        });
        let sounds = self.board.clips.iter().filter_map(|clip| {
            let action = pad(&clip.id);
            Some(json!({
                "action": action, "keys": self.hotkey(&action)?,
                "sound": self.sound_params(clip),
            }))
        });
        let wanted = if self.capturing.is_some() {
            json!([])
        } else {
            Value::Array(actions.chain(sounds).collect())
        };
        if self.hotkeys.given.as_ref() != Some(&wanted) {
            self.engine
                .request("hotkeys", "hotkeys.set", json!({ "hotkeys": wanted }));
            self.hotkeys.given = Some(wanted);
        }
    }

    pub fn hotkey_used(&mut self, action: String, error: Option<String>) {
        if let Some(error) = error {
            self.say(error);
        }
        self.engine.request("sounds", "sounds.state", json!({}));
        self.hotkeys.used = Some((action, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_buttons_of_a_mouse_can_be_hotkeys() {
        let back = MouseButton::Navigate(NavigationDirection::Back);
        assert_eq!(from_mouse(back, Modifiers::default()).unwrap(), "Mouse 4");
        assert_eq!(
            from_mouse(back, Modifiers::control()).unwrap(),
            "Ctrl+Mouse 4"
        );
        assert_eq!(from_mouse(MouseButton::Left, Modifiers::default()), None);
    }

    #[test]
    fn typing_keys_need_a_modifier() {
        let press = |text: &'static str| from_keystroke(&Keystroke::parse(text).unwrap());
        assert_eq!(press("ctrl-alt-m"), Ok(Some("Ctrl+Alt+M".into())));
        assert_eq!(press("f9"), Ok(Some("F9".into())));
        assert!(press("m").is_err() && press("shift-m").is_err() && press("ctrl-f12").is_err());
    }

    #[test]
    fn written_hotkeys_follow_the_same_rules() {
        for (text, keys) in [
            ("alt + ctrl+m", "Ctrl+Alt+M"),
            ("f9", "F9"),
            ("Win+num 3", "Win+Num 3"),
            ("ctrl+page up", "Ctrl+Page Up"),
            ("mouse 5", "Mouse 5"),
        ] {
            assert_eq!(from_text(text).as_deref(), Ok(keys));
        }
        for text in [
            "m",
            "Shift+M",
            "Ctrl+F12",
            "Ctrl+",
            "Hyper+M",
            "",
            "Ctrl+num é",
            "+",
        ] {
            assert!(from_text(text).is_err(), "{text}");
        }
    }
}
