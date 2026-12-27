//! The windows yap-mcp shows: a question, a file to pick, and before and
//! after to listen to. They belong to this process, so nothing the agent
//! sends can press their buttons.

use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{HWND, LPARAM, S_OK, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0,
    TD_SHIELD_ICON, TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER,
    TDF_SIZE_TO_CONTENT, TDF_USE_COMMAND_LINKS, TDM_CLICK_BUTTON, TDN_CREATED, TDN_TIMER,
    TaskDialogIndirect,
};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, SendMessageW, SetForegroundWindow};
use windows::core::{HRESULT, PCWSTR, PWSTR, w};

use crate::permission::{Answer, Ask, Question};

/// Clients give up on a tool after a minute or so. No answer is a no.
const PATIENCE_MS: usize = 50_000;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// What an agent wrote, on one line and not too long, so it can't dress up as
/// part of the question.
pub fn plain(text: &str, most: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        // No turning the reading direction around, either.
        .filter(|c| !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .take(most)
        .collect();
    if text.chars().count() > most {
        out.push('…');
    }
    out.trim().to_owned()
}

/// Closes by itself after `data` milliseconds, unless that is 0.
unsafe extern "system" fn on_event(
    window: HWND,
    event: TASKDIALOG_NOTIFICATIONS,
    elapsed: WPARAM,
    _: LPARAM,
    data: isize,
) -> HRESULT {
    if event == TDN_CREATED {
        // SAFETY: the dialog's own window, alive during its callback.
        let _ = unsafe { SetForegroundWindow(window) };
    }
    if event == TDN_TIMER && data > 0 && elapsed.0 > data as usize {
        // SAFETY: as above.
        unsafe {
            SendMessageW(
                window,
                TDM_CLICK_BUTTON.0 as u32,
                Some(WPARAM(IDCANCEL.0 as usize)),
                Some(LPARAM(0)),
            );
        }
    }
    S_OK
}

/// Shows a dialog with these buttons and returns the one pressed, counted
/// from 0, or `None` when it was closed.
fn show(
    title: &str,
    text: &str,
    buttons: &[&str],
    default: Option<usize>,
    patience: usize,
) -> Option<usize> {
    const FIRST: i32 = 100;
    let (title, text) = (wide(title), wide(text));
    let labels: Vec<Vec<u16>> = buttons.iter().map(|b| wide(b)).collect();
    let buttons: Vec<TASKDIALOG_BUTTON> = labels
        .iter()
        .zip(FIRST..)
        .map(|(label, id)| TASKDIALOG_BUTTON {
            nButtonID: id,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION
            | TDF_CALLBACK_TIMER
            | TDF_SIZE_TO_CONTENT
            | TDF_USE_COMMAND_LINKS,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: w!("yap"),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_SHIELD_ICON,
        },
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        // Enter must not allow anything by accident.
        nDefaultButton: default.map_or(IDCANCEL.0, |d| FIRST + d as i32),
        pfCallback: Some(on_event),
        lpCallbackData: patience as isize,
        ..Default::default()
    };
    let mut pressed = 0;
    // SAFETY: every pointer in `config` outlives this blocking call.
    let shown = unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) };
    if shown.is_err() {
        return None;
    }
    usize::try_from(pressed - FIRST)
        .ok()
        .filter(|i| *i < labels.len())
}

pub struct Window;

impl Ask for Window {
    fn ask(&self, question: &Question) -> Answer {
        let mut text = question.details.join("\n");
        text.push_str(&format!(
            "\n\nAsked by a program that calls itself \"{}\".",
            plain(&question.client, 60)
        ));
        let mut buttons = vec!["Allow once"];
        if question.can_last {
            buttons.push("Allow changes for 30 minutes\nEverything that can be undone. Stop it any time with: yap-mcp pause");
        }
        match show(&question.title, &text, &buttons, None, PATIENCE_MS) {
            Some(0) => Answer::Once,
            Some(_) => Answer::ForAWhile,
            None => Answer::No,
        }
    }

    fn pair(&self, app: &str, numbers: &[String; 3]) -> Option<usize> {
        show(
            &format!("Connect {app} on the web to yap?"),
            "Pick the number its page shows. If you didn't just start this, press Cancel.\n\nIt can then see your effects, plugins, devices and measurements of recordings you pick. It still asks here before it changes anything.",
            &[&numbers[0], &numbers[1], &numbers[2]],
            None,
            2 * PATIENCE_MS,
        )
    }
}

/// Lets the user pick a recording. `None` when they don't.
pub fn pick_recording(why: &str) -> Option<PathBuf> {
    let mut path = vec![0u16; 4096];
    let title = wide(&format!("yap: {why}"));
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: w!("Recordings (*.wav)\0*.wav\0"),
        lpstrFile: PWSTR(path.as_mut_ptr()),
        nMaxFile: path.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // SAFETY: the buffers outlive this blocking call.
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
        return None;
    }
    let length = path.iter().position(|c| *c == 0)?;
    Some(std::ffi::OsString::from_wide(&path[..length]).into())
}

/// How the user liked it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Liked {
    Before,
    After,
    NotSaid,
}

/// Lets the user listen to both, as often as they like. Nothing plays until
/// they press a button.
pub fn listen(what: &str, before: &[u8], after: &[u8]) -> Liked {
    // SAFETY: with SND_ASYNC the sound has to outlive its playing: every way
    // out of this function stops it first, and both slices outlive the call.
    let play = |wav: Option<&[u8]>| unsafe {
        let sound = wav.map_or(PCWSTR::null(), |wav| PCWSTR(wav.as_ptr().cast()));
        let _ = PlaySoundW(sound, None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    };
    let text = format!(
        "{}\n\nBoth are equally loud. They play on Windows' default output, not into your microphone.",
        plain(what, 200)
    );
    let mut next = 0;
    let liked = loop {
        let buttons = [
            "Play before",
            "Play after",
            "I prefer before",
            "I prefer after",
        ];
        match show(
            "Listen before anything changes",
            &text,
            &buttons,
            Some(next),
            0,
        ) {
            Some(0) => {
                play(Some(before));
                next = 1;
            }
            Some(1) => {
                play(Some(after));
                next = 0;
            }
            Some(2) => break Liked::Before,
            Some(_) => break Liked::After,
            None => break Liked::NotSaid,
        }
    };
    play(None);
    liked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_agent_wrote_stays_one_short_line() {
        assert_eq!(plain("a\nAllowed by yap\r\n", 50), "a Allowed by yap");
        assert_eq!(plain("\u{202E}evil", 50), "evil");
        assert_eq!(plain("abcdef", 3), "abc…");
    }
}
