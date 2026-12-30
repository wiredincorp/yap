//! Getting a virtual cable and setting it up: which ones yap points to, the
//! download and setup of VB-CABLE, picking a cable up once it is installed,
//! and saying what is wrong with the one in use.
//!
//! What may be done for the user follows each vendor's licence. VB-CABLE may
//! be handed on unchanged with its name, origin and donation notice, so yap
//! fetches VB-Audio's own package and opens VB-Audio's own setup. The others
//! open the vendor's page, and yap takes over once the cable is there.

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{AnyElement, Context, FontWeight, div, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::app::YapApp;
use crate::cables;
use crate::icons::icon;
use crate::scale::px;
use crate::theme::Palette;
use crate::ui::{button, id, source_link, text, title};
use crate::update::{CREATE_NO_WINDOW, curl, hash, hash_file};

/// VB-Audio's package, pinned to one version. A package that differs
/// is not opened: the vendor's page is, where the newer one is.
const PACKAGE: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";
const PACKAGE_SHA256: &str = "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90";
/// All of its files, as `seal` sums them up.
const UNPACKED_SHA256: &str = "f2265f80476b5ae9c68e99b56d1680fb266aae90e40947930a9b8738c2ede7ea";
const SETUP: &str = "VBCABLE_Setup_x64.exe";
/// The notice VB-Audio's licence asks for.
pub const NOTICE: &str =
    "VB-CABLE is a donationware by VB-Audio, www.vb-cable.com. All participations are welcome.";
/// How long yap waits for a cable the user went to get.
const WANTED_SECS: u64 = 7 * 24 * 3600;

/// A cable the user can get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    VbCable,
    VirtualAudioCable,
    VbCableMore,
}

impl Offer {
    pub fn name(self) -> &'static str {
        match self {
            Self::VbCable => "VB-CABLE",
            Self::VirtualAudioCable => "Virtual Audio Cable Lite",
            Self::VbCableMore => "VB-CABLE A+B",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::VbCable => "Free, by VB-Audio. yap downloads it and opens its setup",
            Self::VirtualAudioCable => "Free for home use. Opens its page",
            Self::VbCableMore => "Two more cables, for a donation. Opens its page",
        }
    }

    fn page(self) -> &'static str {
        match self {
            Self::VbCable => "https://vb-audio.com/Cable/",
            Self::VirtualAudioCable => "https://vac.muzychenko.net/en/download.htm",
            Self::VbCableMore => "https://shop.vb-audio.com/en/win-apps/12-vb-cable-ab.html",
        }
    }
}

/// The cables to offer beside those installed, by their device names.
pub fn offers(installed: &[String]) -> Vec<Offer> {
    let has = |part: &str| {
        installed
            .iter()
            .any(|name| name.to_lowercase().contains(part))
    };
    let mut offers = Vec::new();
    if !has("vb-audio virtual cable") {
        offers.push(Offer::VbCable);
    }
    if !has("virtual audio cable") {
        offers.push(Offer::VirtualAudioCable);
    }
    // Its licence is for people who have the free one already.
    if has("vb-audio virtual cable") && !has("vb-audio cable a") {
        offers.push(Offer::VbCableMore);
    }
    offers
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Progress {
    #[default]
    Idle,
    Downloading,
    /// VB-Audio's setup is open.
    Installing,
    /// The setup was closed. The cable may show up at once or after a restart.
    Installed,
    /// What went wrong, and whether the vendor's page is the way on.
    Failed(String, bool),
}

/// Downloads VB-CABLE and runs its setup, on a thread of its own.
#[derive(Default)]
pub struct Installer {
    progress: Arc<Mutex<Progress>>,
    seen: Progress,
}

impl Installer {
    pub fn progress(&self) -> &Progress {
        &self.seen
    }

    /// Returns true when something changed since the last call.
    fn poll(&mut self) -> bool {
        let now = self.progress.lock().unwrap().clone();
        let changed = now != self.seen;
        self.seen = now;
        changed
    }

    fn start(&mut self) {
        {
            let mut progress = self.progress.lock().unwrap();
            if matches!(*progress, Progress::Downloading | Progress::Installing) {
                return;
            }
            *progress = Progress::Downloading;
        }
        let progress = Arc::clone(&self.progress);
        std::thread::spawn(move || {
            // The files stay open, so locked, until the setup is closed.
            let result = fetch().and_then(|(setup, _locked)| {
                *progress.lock().unwrap() = Progress::Installing;
                run_setup(&setup).map_err(|error| (error, false))
            });
            *progress.lock().unwrap() = match result {
                Ok(()) => Progress::Installed,
                Err((error, page)) => Progress::Failed(error, page),
            };
        });
    }
}

/// Downloads, checks and unpacks the package. Returns its setup program and
/// its locked files.
fn fetch() -> Result<(PathBuf, Vec<fs::File>), (String, bool)> {
    let failed = |error: String| (error, true);
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| failed("There is no folder for the download.".into()))?;
    let folder = PathBuf::from(local).join("MicChain").join("cables");
    fs::create_dir_all(&folder).map_err(|error| failed(error.to_string()))?;
    let package = folder.join("VBCABLE_Driver_Pack46.zip");
    let genuine = |path: &Path| hash(path).is_ok_and(|hash| hash == PACKAGE_SHA256);
    if !genuine(&package) {
        curl(&[
            "--max-time",
            "300",
            "--output",
            &package.to_string_lossy(),
            PACKAGE,
        ])
        .map_err(|error| failed(format!("VB-CABLE did not download: {error}")))?;
        if !genuine(&package) {
            let _ = fs::remove_file(&package);
            return Err(failed(
                "VB-Audio has a different version now. Get it from its page.".into(),
            ));
        }
    }
    // Always unpacked again, so what runs is what was checked.
    let unpacked = folder.join("vb-cable");
    let _ = fs::remove_dir_all(&unpacked);
    fs::create_dir_all(&unpacked).map_err(|error| failed(error.to_string()))?;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let status = Command::new(Path::new(&root).join("System32").join("tar.exe"))
        .arg("-xf")
        .arg(&package)
        .arg("-C")
        .arg(&unpacked)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|error| failed(error.to_string()))?;
    let setup = unpacked.join(SETUP);
    match seal(&unpacked) {
        Ok((sum, files)) if status.success() && sum == UNPACKED_SHA256 => Ok((setup, files)),
        _ => Err(failed("The download could not be unpacked.".into())),
    }
}

/// Opens every file of a folder so that no program can change, replace or
/// remove it while it is open, and sums up their names and contents. The setup
/// runs as administrator from a folder that any program of the user can write
/// to, so what was checked has to stay what runs.
fn seal(folder: &Path) -> Result<(String, Vec<fs::File>), String> {
    let mut paths = fs::read_dir(folder)
        .and_then(|entries| {
            entries
                .map(|e| Ok(e?.path()))
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| error.to_string())?;
    paths.sort();
    let (mut sum, mut files) = (Sha256::new(), Vec::new());
    for path in paths {
        let mut file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path)
            .map_err(|error| error.to_string())?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        sum.update(format!("{} {name}\n", hash_file(&mut file)?));
        files.push(file);
    }
    let sum = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((sum, files))
}

/// Opens the vendor's setup as administrator, which Windows asks the user
/// about, and waits until it is closed.
fn run_setup(setup: &Path) -> Result<(), String> {
    let file = HSTRING::from(setup);
    let folder = HSTRING::from(setup.parent().unwrap_or(setup));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(folder.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call; the process handle is ours and
    // is closed once.
    unsafe {
        ShellExecuteExW(&mut info).map_err(|error| {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                "The setup needs your permission to install a driver.".to_owned()
            } else {
                format!("VB-CABLE's setup did not open: {}", error.message())
            }
        })?;
        if !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

/// A cable as the engine's "cables.list" reports it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CableStatus {
    pub name: String,
    pub playback: CableEnd,
    pub recording: CableEnd,
    pub problems: Vec<Problem>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CableEnd {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Problem {
    pub message: String,
}

/// A cable the user can pick, also one turned off in Windows.
pub struct Choice {
    pub name: String,
    pub playback_id: String,
    pub detail: String,
    pub on: bool,
}

/// What the user went to get a cable for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Microphone,
    Headphones,
}

/// The note kept while a cable is being installed, also over a restart.
struct Wanted {
    /// The cables there were before.
    known: Vec<String>,
    /// The Windows default devices before: a cable's setup can take them.
    defaults: Vec<String>,
    headphones: bool,
}

fn read_wanted(note: Option<&Value>, now: u64) -> Option<Wanted> {
    let note = note?;
    let at = note["at"].as_u64()?;
    let texts = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect()
    };
    (at <= now && now - at < WANTED_SECS).then(|| Wanted {
        known: texts(&note["known"]),
        defaults: texts(&note["defaults"]),
        headphones: note["headphones"] == true,
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

const WANTED: &str = "CableWanted";

impl YapApp {
    /// Goes for `offer`: installs it, or opens its page. yap picks the cable
    /// up when it appears.
    pub fn get_cable(&mut self, offer: Offer, purpose: Purpose, cx: &mut Context<Self>) {
        let known: Vec<String> = cables::find(&self.devices)
            .into_iter()
            .map(|cable| cable.playback_id)
            .collect();
        let defaults: Vec<&str> = self
            .devices
            .iter()
            .filter(|device| device.is_default)
            .map(|device| device.id.as_str())
            .collect();
        let note = json!({
            "at": now(),
            "known": known,
            "defaults": defaults,
            "headphones": purpose == Purpose::Headphones,
        });
        self.prefs.set(WANTED, note);
        let refused = matches!(self.cable_installer.progress(), Progress::Failed(_, true));
        if offer == Offer::VbCable && !refused {
            self.cable_installer.start();
        } else {
            cx.open_url(offer.page());
        }
    }

    pub fn poll_cables(&mut self) -> bool {
        self.cable_installer.poll()
    }

    /// Looks at the devices for a cable the user went to get, and uses it.
    pub fn take_new_cable(&mut self) {
        let Some(wanted) = read_wanted(self.prefs.get(WANTED), now()) else {
            return;
        };
        let Some(cable) = cables::find(&self.devices)
            .into_iter()
            .find(|cable| !wanted.known.contains(&cable.playback_id))
        else {
            return;
        };
        self.prefs.set(WANTED, Value::Null);
        self.cable_installer = Installer::default();
        self.engine.request(
            "cable.prepared",
            "cables.prepare",
            json!({ "playbackId": cable.playback_id, "keepDefaults": wanted.defaults }),
        );
        if wanted.headphones {
            self.audio.settings.headphones.source_device_id = Some(cable.playback_id.clone());
            self.audio.settings.headphones.route_windows_output = true;
            if let Ok(route) = self.headphone_route() {
                self.audio.settings.headphones.enabled = true;
                self.audio.settings.headphones.output_device_id = Some(route.headphones.id.clone());
                self.engine.send_fire_and_forget(
                    "headphones.configure",
                    json!({
                        "enabled": true,
                        "sourceDeviceId": cable.playback_id,
                        "outputDeviceId": route.headphones.id,
                        "routeWindowsOutput": true,
                    }),
                );
                let (name, _) = cables::split_name(&route.headphones.name);
                self.say(format!("Headphone effects are on for {name}."));
            } else {
                self.say(format!("{} is ready for headphone effects.", cable.name));
            }
            return;
        }
        self.route_to_cable(&cable.playback_id);
        self.say(format!("yap now plays into {}.", cable.name));
        // Which microphone to choose is on this page.
        if self.guide.is_none() {
            self.open_guide(crate::guide::APPS);
        }
    }

    /// Sets the cable in use up again, after a problem with it was shown.
    pub fn fix_cable(&mut self) {
        if let Some(cable) = self.cable_in_use() {
            self.engine.request(
                "cable.prepared",
                "cables.prepare",
                json!({ "playbackId": cable.playback_id }),
            );
        }
    }

    /// What keeps other apps from hearing yap through the cable in use.
    pub fn cable_problem(&self) -> Option<&str> {
        let used = self.audio.settings.render_device_id.as_deref()?;
        self.cable_states
            .iter()
            .find(|cable| cable.playback.id.eq_ignore_ascii_case(used))
            .and_then(|cable| cable.problems.first())
            .map(|problem| problem.message.as_str())
    }

    pub fn cable_choices(&self) -> Vec<Choice> {
        let used = self.cable_in_use();
        let mut choices: Vec<Choice> = cables::find(&self.devices)
            .into_iter()
            .map(|cable| Choice {
                detail: format!("Other apps pick “{}”", cable.recording_name),
                on: used.as_ref() == Some(&cable),
                name: cable.name,
                playback_id: cable.playback_id,
            })
            .collect();
        for cable in &self.cable_states {
            let off = !(cable.playback.enabled && cable.recording.enabled);
            if off && !choices.iter().any(|c| c.playback_id == cable.playback.id) {
                choices.push(Choice {
                    name: cable.name.clone(),
                    playback_id: cable.playback.id.clone(),
                    detail: "Turned off in Windows. Picking it turns it on".into(),
                    on: false,
                });
            }
        }
        choices
    }

    pub fn cable_offers(&self) -> Vec<Offer> {
        let installed: Vec<String> = self
            .devices
            .iter()
            .map(|device| device.name.clone())
            .chain(self.cable_states.iter().map(|c| c.playback.name.clone()))
            .collect();
        offers(&installed)
    }

    /// How getting `offer` is going, or what it is.
    pub fn offer_detail(&self, offer: Offer) -> String {
        match self.cable_installer.progress() {
            _ if offer != Offer::VbCable => offer.detail().into(),
            Progress::Idle => offer.detail().into(),
            Progress::Downloading => "Downloading…".into(),
            Progress::Installing => "Choose Install Driver in the VB-CABLE window".into(),
            Progress::Installed => {
                "Installed? Restart Windows if it is not listed yet. yap picks it by itself".into()
            }
            Progress::Failed(error, true) => format!("{error} Press to open its page"),
            Progress::Failed(error, false) => format!("{error} Press to try again"),
        }
    }

    /// The cables that can be had, one row each.
    pub fn render_cable_offers(&self, cx: &mut Context<Self>, p: Palette) -> Option<AnyElement> {
        let offers = self.cable_offers();
        if offers.is_empty() {
            return None;
        }
        let heading = if self.cable_choices().is_empty() {
            "Get one"
        } else {
            "Get another"
        };
        let mut rows = div().flex().flex_col().gap_2();
        for &offer in &offers {
            let glyph = match offer {
                Offer::VbCable => "icons/plus.svg",
                _ => "icons/popout.svg",
            };
            rows = rows.child(
                div()
                    .id(id(format!("get cable {}", offer.name())))
                    .px_4()
                    .h(px(54.0))
                    .rounded(px(12.0))
                    .bg(p.button_bg)
                    .hover(move |s| s.bg(p.button_hover_bg))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon(glyph, px(16.0), p.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                text(offer.name(), 13.5, p.text_primary)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                text(self.offer_detail(offer), 11.5, p.text_secondary).truncate(),
                            ),
                    )
                    // The others open their page themselves.
                    .when(offer == Offer::VbCable, |el| {
                        el.child(source_link("vb-audio.com", offer.page().into(), p))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.get_cable(offer, Purpose::Microphone, cx);
                        cx.notify();
                    })),
            );
        }
        let vb = offers.contains(&Offer::VbCable);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(text(heading, 12.0, p.text_secondary))
                .child(rows)
                .when(vb, |el| el.child(text(NOTICE, 11.0, p.text_tertiary)))
                .into_any_element(),
        )
    }

    /// What is wrong with the cable in use, with a button that puts it right.
    pub fn render_cable_problem(&self, cx: &mut Context<Self>, p: Palette) -> Option<AnyElement> {
        let problem = self.cable_problem()?.to_owned();
        Some(
            div()
                .p_4()
                .rounded(px(12.0))
                .bg(p.track_bg)
                .flex()
                .items_center()
                .gap_3()
                .child(icon("icons/info.svg", px(16.0), p.amber))
                .child(title(problem, 12.5, p).flex_1().min_w_0())
                .child(button("cable-fix", p).child("Fix").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.fix_cable();
                        cx.notify();
                    },
                )))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_folder_stays_what_was_checked() {
        let folder = std::env::temp_dir().join(format!("yap-seal-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (setup, other) = (folder.join("a.exe"), folder.join("b.sys"));
        fs::write(&setup, "one").unwrap();
        fs::write(&other, "two").unwrap();
        let (sum, files) = seal(&folder).unwrap();
        assert!(fs::write(&setup, "bad").is_err());
        assert!(fs::remove_file(&other).is_err());
        assert!(fs::rename(&other, folder.join("c.sys")).is_err());
        assert!(fs::rename(&folder, folder.with_extension("old")).is_err());
        // Reading, as the setup does, still works.
        assert_eq!(fs::read(&setup).unwrap(), b"one");
        assert_eq!(seal(&folder).unwrap().0, sum);
        drop(files);
        // One more file, or another content, is another package.
        fs::write(folder.join("version.dll"), "").unwrap();
        assert_ne!(seal(&folder).unwrap().0, sum);
        fs::remove_file(folder.join("version.dll")).unwrap();
        assert_eq!(seal(&folder).unwrap().0, sum);
        fs::write(&other, "bad").unwrap();
        assert_ne!(seal(&folder).unwrap().0, sum);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn offers_what_is_not_installed() {
        let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            offers(&names(&["Speakers (Steam Streaming Microphone)"])),
            [Offer::VbCable, Offer::VirtualAudioCable]
        );
        assert_eq!(
            offers(&names(&[
                "CABLE Input (VB-Audio Virtual Cable)",
                "Line 1 (Virtual Audio Cable)"
            ])),
            [Offer::VbCableMore]
        );
        assert!(
            offers(&names(&[
                "CABLE Input (VB-Audio Virtual Cable)",
                "CABLE-A Input (VB-Audio Cable A)",
                "Line 1 (Virtual Audio Cable)"
            ]))
            .is_empty()
        );
    }

    #[test]
    fn a_cable_is_waited_for_over_a_restart_but_not_forever() {
        let note = json!({
            "at": 1000, "known": ["steam"], "defaults": ["phones"], "headphones": false
        });
        let wanted = read_wanted(Some(&note), 5000).unwrap();
        assert_eq!(wanted.known, ["steam"]);
        assert_eq!(wanted.defaults, ["phones"]);
        assert!(!wanted.headphones);
        assert!(read_wanted(Some(&note), 1000 + WANTED_SECS).is_none());
        assert!(read_wanted(Some(&note), 10).is_none());
        assert!(read_wanted(Some(&Value::Null), 5000).is_none());
        assert!(read_wanted(None, 5000).is_none());
    }

    #[test]
    fn reads_what_the_engine_says_about_cables() {
        let cable: CableStatus = serde_json::from_value(json!({
            "name": "Steam Streaming Microphone",
            "playback": { "id": "p", "name": "Speakers", "enabled": true, "sampleRate": 48000 },
            "recording": { "id": "r", "name": "Microphone", "enabled": false },
            "problems": [{ "kind": "off", "message": "It is off" }]
        }))
        .unwrap();
        assert!(cable.playback.enabled && !cable.recording.enabled);
        assert_eq!(cable.problems[0].message, "It is off");
    }
}
