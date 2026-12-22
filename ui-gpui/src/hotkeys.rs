//! Global hotkeys: they work while another app has the keyboard. Stored in
//! ui.json as "Ctrl+Alt+M", as the WinUI app writes them.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use gpui::Keystroke;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
};

/// The actions Settings lists: the ui.json key and its title.
pub const ACTIONS: [(&str, &str); 4] = [
    ("mute", "Mute or unmute"),
    ("pushToTalk", "Push to talk"),
    ("monitor", "Listen to yourself on or off"),
    ("stopSounds", "Stop all sounds"),
];

/// The action that plays one sound; the WinUI app's name for it too.
pub fn pad(sound: &str) -> String {
    format!("pad:{sound}")
}

pub fn pad_id(action: &str) -> Option<&str> {
    action.strip_prefix("pad:")
}

#[derive(Debug, Clone)]
pub enum HotkeyEvent {
    Pressed(String),
    /// Push to talk was let go.
    Released,
    /// Windows refused a key, usually because another app has it.
    Refused(String),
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

/// Reads "Ctrl+Alt+M" into RegisterHotKey's modifier flags and virtual key.
fn parse(text: &str) -> Option<(u32, u32)> {
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = virtual_key(parts.pop()?)?;
    let mut modifiers = 0;
    for part in parts {
        modifiers |= match part.to_ascii_lowercase().as_str() {
            "alt" => 1,
            "ctrl" | "control" => 2,
            "shift" => 4,
            "win" | "windows" => 8,
            _ => return None,
        };
    }
    Some((modifiers, key))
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
    let Some(code) = virtual_key(&name) else {
        return Err("yap can't use that key. Try a letter, number or function key.");
    };
    if code == 0x7B {
        return Err("Windows keeps F12 for debuggers. Pick another key.");
    }
    let held = &stroke.modifiers;
    let alone = (0x70..=0x87).contains(&code) || matches!(code, 0x13 | 0x91);
    if !(held.control || held.alt || held.platform || alone) {
        return Err("Add Ctrl, Alt or Win, or that key would stop typing in every app.");
    }
    let mut parts = Vec::new();
    for (down, label) in [
        (held.control, "Ctrl"),
        (held.alt, "Alt"),
        (held.shift, "Shift"),
        (held.platform, "Win"),
    ] {
        if down {
            parts.push(label.to_owned());
        }
    }
    parts.push(name);
    Ok(Some(parts.join("+")))
}

const APPLY: u32 = WM_APP + 1;

/// The thread that owns the registrations.
pub struct Hotkeys {
    thread: u32,
    updates: Sender<Vec<(String, String)>>,
    events: Receiver<HotkeyEvent>,
}

impl Hotkeys {
    pub fn start() -> Self {
        let (updates, incoming) = channel::<Vec<(String, String)>>();
        let (outgoing, events) = channel();
        let (ready, started) = channel();
        thread::Builder::new()
            .name("yap-gpui-hotkeys".into())
            .spawn(move || run(&incoming, &outgoing, &ready))
            .expect("spawn hotkey thread");
        Self {
            thread: started.recv().unwrap_or_default(),
            updates,
            events,
        }
    }

    /// Replaces every registration with `keys`: action and "Ctrl+Alt+M".
    pub fn set(&self, keys: Vec<(String, String)>) {
        if self.updates.send(keys).is_ok() {
            // SAFETY: posts a plain message to our own thread's queue.
            unsafe {
                let _ = PostThreadMessageW(self.thread, APPLY, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn poll(&self) -> Option<HotkeyEvent> {
        self.events.try_recv().ok()
    }
}

fn run(
    incoming: &Receiver<Vec<(String, String)>>,
    events: &Sender<HotkeyEvent>,
    ready: &Sender<u32>,
) {
    let mut active: Vec<(String, u32)> = Vec::new();
    // SAFETY: a message loop on this thread; hotkeys are registered and
    // removed on the thread that receives them, as Windows requires.
    unsafe {
        let mut message = MSG::default();
        // Creates the queue before anyone posts to it.
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            match message.message {
                APPLY => {
                    let Ok(keys) = incoming.try_recv() else {
                        continue;
                    };
                    for id in 0..active.len() {
                        let _ = UnregisterHotKey(None, id as i32 + 1);
                    }
                    active.clear();
                    for (action, text) in keys {
                        let id = active.len() as i32 + 1;
                        let registered = parse(&text).filter(|(modifiers, key)| {
                            RegisterHotKey(
                                None,
                                id,
                                HOT_KEY_MODIFIERS(*modifiers) | MOD_NOREPEAT,
                                *key,
                            )
                            .is_ok()
                        });
                        match registered {
                            Some((_, key)) => active.push((action, key)),
                            None => {
                                let _ = events.send(HotkeyEvent::Refused(text));
                            }
                        }
                    }
                }
                WM_HOTKEY => {
                    let Some((action, key)) = active.get(message.wParam.0.wrapping_sub(1)).cloned()
                    else {
                        continue;
                    };
                    let _ = events.send(HotkeyEvent::Pressed(action.clone()));
                    if action == "pushToTalk" {
                        // Hotkeys only report presses; watch for the release.
                        while GetAsyncKeyState(key as i32) < 0 {
                            thread::sleep(Duration::from_millis(8));
                        }
                        let _ = events.send(HotkeyEvent::Released);
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_keys_the_winui_app_writes() {
        assert_eq!(parse("Ctrl+Alt+M"), Some((3, 0x4D)));
        assert_eq!(parse("Num 5"), Some((0, 0x65)));
        assert_eq!(parse("Shift+F13"), Some((4, 0x7C)));
        assert_eq!(parse("Ctrl+"), None);
        assert_eq!(parse("Hyper+M"), None);
    }

    #[test]
    fn typing_keys_need_a_modifier() {
        let press = |text: &'static str| from_keystroke(&Keystroke::parse(text).unwrap());
        assert_eq!(press("ctrl-alt-m"), Ok(Some("Ctrl+Alt+M".into())));
        assert_eq!(press("f9"), Ok(Some("F9".into())));
        assert!(press("m").is_err() && press("shift-m").is_err() && press("ctrl-f12").is_err());
    }
}
