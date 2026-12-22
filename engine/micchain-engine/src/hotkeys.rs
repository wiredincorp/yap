//! Global hotkeys: they work while another app has the keyboard, and while
//! yap's window is closed. The app keeps them (in ui.json, as "Ctrl+Alt+M")
//! and hands them over with `hotkeys.set`; nothing is registered until the
//! user sets one.
//!
//! Keys are registered with `RegisterHotKey`, so there is no keyboard hook.
//! Windows has no such registration for mouse buttons: those are looked at
//! every few milliseconds, only while one is in use, and still do what they
//! do in the app under the pointer.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, KillTimer, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetTimer, WM_APP,
    WM_HOTKEY, WM_TIMER,
};

/// Mute goes off while this one is held.
pub const PUSH_TO_TALK: &str = "pushToTalk";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hotkey {
    pub action: String,
    /// "Ctrl+Alt+M" or "Mouse 4".
    pub keys: String,
    /// For an action that plays a sound: what to play.
    pub sound: Option<Sound>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sound {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub start_ms: f64,
    pub end_ms: Option<f64>,
    #[serde(default = "unity")]
    pub gain: f32,
}

fn unity() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq)]
pub enum HotkeyEvent {
    Pressed(Hotkey),
    /// Push to talk was let go.
    Released,
}

const NAMED: [(&str, u32); 30] = [
    ("Mouse 4", 0x05),
    ("Mouse 5", 0x06),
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

fn is_mouse(key: u32) -> bool {
    matches!(key, 0x05 | 0x06)
}

const APPLY: u32 = WM_APP + 1;
/// How often mouse buttons, and the release of push to talk, are looked at.
const LOOK_MS: u32 = 8;

type Update = (Vec<Hotkey>, Sender<Vec<String>>);

/// The thread that owns the registrations.
pub struct Hotkeys {
    thread: u32,
    updates: Mutex<Sender<Update>>,
}

impl Hotkeys {
    /// `happened` runs on the hotkey thread and must not block.
    pub fn start(happened: impl Fn(HotkeyEvent) + Send + 'static) -> Self {
        let (updates, incoming) = channel();
        let (ready, started) = channel();
        let spawned = thread::Builder::new()
            .name("yap-hotkeys".into())
            .spawn(move || run(&incoming, &happened, &ready));
        if let Err(error) = spawned {
            crate::warn!("hotkeys: {error}");
        }
        Self {
            thread: started.recv().unwrap_or_default(),
            updates: Mutex::new(updates),
        }
    }

    /// Replaces every hotkey. Returns the actions whose keys Windows refused,
    /// usually because another app has them. Blocks for a moment.
    pub fn set(&self, keys: Vec<Hotkey>) -> Vec<String> {
        let (answer, refused) = channel();
        let sent = {
            let updates = self
                .updates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            updates.send((keys, answer)).is_ok()
        };
        if sent {
            // SAFETY: posts a plain message to our own thread's queue.
            unsafe {
                let _ = PostThreadMessageW(self.thread, APPLY, WPARAM(0), LPARAM(0));
            }
        }
        refused
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_default()
    }
}

fn down(key: u32) -> bool {
    // SAFETY: reads the state of a key.
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

/// Whether exactly these modifiers are held, as for a registered key.
fn held_modifiers() -> u32 {
    [(0x12, 1), (0x11, 2), (0x10, 4), (0x5B, 8), (0x5C, 8)]
        .into_iter()
        .filter(|(key, _)| down(*key))
        .fold(0, |all, (_, flag)| all | flag)
}

struct Active {
    hotkey: Hotkey,
    modifiers: u32,
    key: u32,
}

fn run(incoming: &Receiver<Update>, happened: &impl Fn(HotkeyEvent), ready: &Sender<u32>) {
    let mut active: Vec<Active> = Vec::new();
    // Mouse buttons that are down, and the key push to talk is held with.
    let mut pressed: HashSet<u32> = HashSet::new();
    let mut talking: Option<u32> = None;
    let mut timer = 0;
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
                    while let Ok((keys, answer)) = incoming.try_recv() {
                        for (id, old) in active.iter().enumerate() {
                            if !is_mouse(old.key) {
                                let _ = UnregisterHotKey(None, id as i32 + 1);
                            }
                        }
                        active.clear();
                        pressed.clear();
                        let mut refused = Vec::new();
                        for hotkey in keys {
                            let id = active.len() as i32 + 1;
                            let registered = parse(&hotkey.keys).filter(|(modifiers, key)| {
                                is_mouse(*key)
                                    || RegisterHotKey(
                                        None,
                                        id,
                                        HOT_KEY_MODIFIERS(*modifiers) | MOD_NOREPEAT,
                                        *key,
                                    )
                                    .is_ok()
                            });
                            match registered {
                                Some((modifiers, key)) => {
                                    // A button that is down now was not pressed for this.
                                    if is_mouse(key) && down(key) {
                                        pressed.insert(key);
                                    }
                                    active.push(Active {
                                        hotkey,
                                        modifiers,
                                        key,
                                    });
                                }
                                None => refused.push(hotkey.action),
                            }
                        }
                        let _ = answer.send(refused);
                    }
                }
                WM_HOTKEY => {
                    let Some(hit) = active.get(message.wParam.0.wrapping_sub(1)) else {
                        continue;
                    };
                    if hit.hotkey.action == PUSH_TO_TALK {
                        talking = Some(hit.key);
                    }
                    happened(HotkeyEvent::Pressed(hit.hotkey.clone()));
                }
                WM_TIMER => {
                    for hit in active.iter().filter(|a| is_mouse(a.key)) {
                        if !down(hit.key) {
                            pressed.remove(&hit.key);
                        } else if hit.modifiers == held_modifiers() && !pressed.contains(&hit.key) {
                            pressed.insert(hit.key);
                            if hit.hotkey.action == PUSH_TO_TALK {
                                talking = Some(hit.key);
                            }
                            happened(HotkeyEvent::Pressed(hit.hotkey.clone()));
                        }
                    }
                    if talking.is_some_and(|key| !down(key)) {
                        talking = None;
                        happened(HotkeyEvent::Released);
                    }
                }
                _ => {}
            }
            let look = talking.is_some() || active.iter().any(|a| is_mouse(a.key));
            if look && timer == 0 {
                timer = SetTimer(None, 0, LOOK_MS, None);
            } else if !look && timer != 0 {
                let _ = KillTimer(None, timer);
                timer = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_keys_the_app_writes() {
        assert_eq!(parse("Ctrl+Alt+M"), Some((3, 0x4D)));
        assert_eq!(parse("Num 5"), Some((0, 0x65)));
        assert_eq!(parse("Shift+F13"), Some((4, 0x7C)));
        assert_eq!(parse("Ctrl+Mouse 4"), Some((2, 0x05)));
        assert_eq!(parse("Ctrl+"), None);
        assert_eq!(parse("Hyper+M"), None);
    }

    #[test]
    fn says_which_keys_are_taken() {
        let key = |action: &str, keys: &str| Hotkey {
            action: action.to_owned(),
            keys: keys.to_owned(),
            sound: None,
        };
        // Keys no one has: F24 and F23 with every modifier.
        let (one, two) = (Hotkeys::start(|_| {}), Hotkeys::start(|_| {}));
        let ours = key("mute", "Ctrl+Alt+Shift+Win+F24");
        assert!(one.set(vec![ours.clone()]).is_empty());
        let answer = two.set(vec![ours.clone(), key("monitor", "Ctrl+Alt+Shift+Win+F23")]);
        assert_eq!(answer, ["mute"]);
        // Once let go, the other can have it.
        assert!(one.set(Vec::new()).is_empty());
        assert!(two.set(vec![ours, key("bypass", "Mouse 5")]).is_empty());
        assert_eq!(two.set(vec![key("mute", "Nonsense")]), ["mute"]);
        two.set(Vec::new());
    }
}
