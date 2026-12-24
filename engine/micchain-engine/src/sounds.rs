//! The soundboard and app audio: sounds and other apps' sound that the audio
//! core mixes into the processed microphone (see `micchain_core::mix`).
//!
//! The app keeps the soundboard's list and its files (WAV, converted when
//! they are added) and asks for a sound by path; this side decodes it once,
//! at the rate the microphone path runs at, and keeps it for the next time.
//! App audio routes are kept here, next to the settings, so they keep working
//! while no window is open.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use micchain_core::apps::{self, AppCapture, AppEar};
use micchain_core::mix::{self, Bus, Clip, SourceHandle};

use crate::app_output::{AppOutput, AppView};
use crate::channels::{DEFAULT_GROUP, group_key};
use crate::once::{Place, destination};
use crate::processes::{self, ProcessEntry};
use crate::same_app;
use serde::{Deserialize, Serialize};

/// Longest sound the soundboard plays, in seconds.
const MAX_SECONDS: u64 = 600;
/// How much decoded sound is kept between plays, in bytes: about a minute at
/// 48 kHz. Reading a short sound again takes a few milliseconds.
const KEPT_BYTES: usize = 24 << 20;
/// How long a sound that is not played again stays decoded.
const KEPT_FOR: Duration = Duration::from_secs(3 * 60);
/// How long yap goes on listening to apps after the mixer last asked.
const LISTEN: Duration = Duration::from_secs(6);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A stable, non-zero key for a name (FNV-1a).
pub fn key(name: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in name.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash | 1
}

/// Reads a WAV file's audio as interleaved stereo: 8, 16, 24 or 32-bit PCM
/// and 32 or 64-bit float, plain or extensible.
pub fn read_wav(bytes: &[u8]) -> Result<(u32, Vec<f32>), String> {
    let bad = || "not a WAV file yap can read".to_owned();
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad());
    }
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let mut format = None;
    let mut data = None;
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32_at(at + 4) as usize;
        let body = at + 8;
        let end = body.saturating_add(size).min(bytes.len());
        if id == b"fmt " && end - body >= 16 {
            let mut tag = u16_at(body);
            if tag == 0xFFFE && end - body >= 26 {
                // WAVE_FORMAT_EXTENSIBLE: the sub-format GUID starts with the tag.
                tag = u16_at(body + 24);
            }
            format = Some((tag, u16_at(body + 2), u32_at(body + 4), u16_at(body + 14)));
        } else if id == b"data" {
            data = Some(&bytes[body..end]);
        }
        at = body.saturating_add(size + (size & 1));
    }
    let (tag, channels, rate, bits) = format.ok_or_else(bad)?;
    let data = data.ok_or_else(bad)?;
    if channels == 0 || !(8_000..=384_000).contains(&rate) {
        return Err(bad());
    }
    let samples: Vec<f32> = match (tag, bits) {
        (1, 8) => data
            .iter()
            .map(|&b| (f32::from(b) - 128.0) / 128.0)
            .collect(),
        (1, 16) => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
            .collect(),
        (1, 24) => data
            .as_chunks::<3>()
            .0
            .iter()
            .map(|b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0)
            .collect(),
        (1, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| i32::from_le_bytes(*b) as f32 / 2_147_483_648.0)
            .collect(),
        (3, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect(),
        (3, 64) => data
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| f64::from_le_bytes(*b) as f32)
            .collect(),
        _ => {
            return Err(format!(
                "this WAV format ({tag}, {bits}-bit) is not supported"
            ));
        }
    };
    let channels = usize::from(channels);
    let whole = samples.len() / channels * channels;
    if (whole / channels) as u64 > u64::from(rate) * MAX_SECONDS {
        return Err(format!(
            "sounds can be up to {} minutes long",
            MAX_SECONDS / 60
        ));
    }
    Ok((rate, mix::to_stereo(&samples[..whole], channels)))
}

/// A sound decoded for the rate of its clip. Only that is kept, not the
/// file's own samples: the rate hardly ever changes, and then it is read again.
struct Cached {
    modified: Option<SystemTime>,
    clip: Clip,
    used: Instant,
}

impl Cached {
    fn bytes(&self) -> usize {
        size_of_val(&*self.clip.samples)
    }
}

/// Drops what was not played for `KEPT_FOR`, then the longest unplayed until
/// the rest fits in `KEPT_BYTES`. The last one played stays, however long, for
/// it is the likeliest to be played again. A sound that still plays has its
/// own hold on its samples.
fn trim(cache: &mut HashMap<PathBuf, Cached>, now: Instant) {
    cache.retain(|_, sound| now.saturating_duration_since(sound.used) < KEPT_FOR);
    let mut total: usize = cache.values().map(Cached::bytes).sum();
    while total > KEPT_BYTES && cache.len() > 1 {
        let oldest = cache.iter().min_by_key(|(_, sound)| sound.used);
        let Some(path) = oldest.map(|(path, _)| path.clone()) else {
            break;
        };
        total -= cache.remove(&path).map_or(0, |sound| sound.bytes());
    }
}

/// What a soundboard sound is doing, for the app.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playing {
    pub id: String,
    pub progress: f32,
}

#[derive(Default)]
pub struct Sounds {
    cache: Mutex<HashMap<PathBuf, Cached>>,
    ids: Mutex<HashMap<u64, String>>,
}

impl Sounds {
    /// Decodes `path` for `rate`, or takes it from the cache.
    fn clip(&self, path: &Path, rate: u32) -> Result<Clip, String> {
        let modified = std::fs::metadata(path)
            .map_err(|e| format!("could not open the sound: {e}"))?
            .modified()
            .ok();
        if let Some(cached) = lock(&self.cache).get_mut(path)
            && cached.modified == modified
            && cached.clip.rate == rate
        {
            cached.used = Instant::now();
            return Ok(cached.clip.clone());
        }
        let bytes = std::fs::read(path).map_err(|e| format!("could not read the sound: {e}"))?;
        let (source_rate, source) = read_wav(&bytes)?;
        drop(bytes);
        let samples = if source_rate == rate {
            source
        } else {
            mix::resample(&source, source_rate, rate)
        };
        let clip = Clip {
            rate,
            samples: samples.into(),
        };
        let used = Instant::now();
        let mut cache = lock(&self.cache);
        cache.insert(
            path.to_path_buf(),
            Cached {
                modified,
                clip: clip.clone(),
                used,
            },
        );
        trim(&mut cache, used);
        Ok(clip)
    }

    /// Forgets sounds that were not played for a while. Called now and then.
    pub fn tidy(&self) {
        trim(&mut lock(&self.cache), Instant::now());
        // What has ended still holds its samples until it is collected, which
        // only happens by itself while a window asks what plays.
        Bus::get().collect();
    }

    /// Plays sound `id` from `path`, between `start_ms` and `end_ms` (the
    /// end of the file when `None`), at `gain`. Playing a sound that plays
    /// starts it again.
    pub fn play(
        &self,
        id: &str,
        path: &Path,
        start_ms: f64,
        end_ms: Option<f64>,
        gain: f32,
    ) -> Result<(), String> {
        let bus = Bus::get();
        let rate = bus.rate().ok_or("Start audio to play sounds.")?;
        let clip = self.clip(path, rate)?;
        let at = |ms: f64| (ms.max(0.0) * f64::from(rate) / 1000.0) as usize;
        let start = at(start_ms);
        let end = end_ms.map_or(clip.frames(), at);
        let key = key(id);
        lock(&self.ids).insert(key, id.to_owned());
        bus.stop(Some(key))?;
        bus.play(key, &clip, start, end, gain)
    }

    pub fn stop(&self, id: Option<&str>) -> Result<(), String> {
        Bus::get().stop(id.map(key))
    }

    pub fn playing(&self) -> Vec<Playing> {
        let ids = lock(&self.ids);
        Bus::get()
            .playing()
            .into_iter()
            .filter_map(|(key, progress)| {
                ids.get(&key).map(|id| Playing {
                    id: id.clone(),
                    progress,
                })
            })
            .collect()
    }
}

/// An app whose sound goes into the microphone, by executable name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppRoute {
    /// The executable's file name, lower case, such as `spotify.exe`.
    pub exe: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default = "unity")]
    pub gain: f32,
    /// Where the executable was last seen, for its icon while it is closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The app group (channel) it plays through; `None` for the default
    /// group, as in files from before groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Send it to the quiet output while it is captured, so it plays only
    /// through its channel (see `app_output`). Off in older files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off_speakers: bool,
}

fn unity() -> f32 {
    1.0
}

/// An app for the app audio page: one that plays sound now, or one with a route.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub exe: String,
    pub name: String,
    pub running: bool,
    /// Has an audio session that is playing now.
    pub active: bool,
    /// Makes a sound now, rather than only keeping its session open.
    pub audible: bool,
    pub enabled: bool,
    pub gain: f32,
    /// Its sound reaches the microphone now.
    pub capturing: bool,
    pub error: Option<String>,
    /// Its recent peak in the mix, linear.
    pub level: f32,
    /// The executable's full path, for its icon; unknown for an app not seen yet.
    pub path: Option<String>,
    /// Its app group; `None` for the default one.
    pub group: Option<String>,
    /// The user marked it to leave the speakers while it is captured.
    pub off_speakers: bool,
    /// It plays to the quiet output now, not the speakers.
    pub speakers_off: bool,
    /// Why its output couldn't be changed.
    pub output_error: Option<String>,
}

struct Running {
    capture: AppCapture,
    handle: SourceHandle,
    pid: u32,
}

/// Hears whether an app that is not shared makes a sound.
struct Ear {
    ear: AppEar,
    /// The top of the app's processes.
    pid: u32,
    asked: Instant,
}

#[derive(Default)]
struct AppState {
    routes: Vec<AppRoute>,
    running: HashMap<String, Running>,
    ears: HashMap<String, Ear>,
    errors: HashMap<String, String>,
    names: HashMap<String, String>,
    /// Executable paths by file name, from apps seen playing.
    paths: HashMap<String, String>,
    /// Helpers seen running that have a route from when they were apps of
    /// their own, and the app of each.
    helpers: HashMap<String, String>,
    /// Devices that were Windows' default output while yap ran.
    defaults: HashSet<String>,
}

impl AppState {
    fn note_helpers(&mut self, list: &[ProcessEntry]) {
        for entry in list {
            if let Some(part) = &entry.part
                && self.routes.iter().any(|r| r.exe == *part)
            {
                self.helpers.insert(part.clone(), entry.exe.clone());
                if let Some(path) = main_path(list, &entry.exe) {
                    self.paths.insert(entry.exe.clone(), path);
                }
            }
        }
    }
}

/// What is left to do with the channels after a helper's route went to its app.
#[derive(Debug, PartialEq)]
pub enum TakenIn {
    /// Nothing: it was not shared.
    Done,
    /// The app has the helper's channel now, and gives it this name.
    Renamed(String, String),
    /// Both were shared: the first channel goes into the second, at this
    /// much of its level.
    Merged(String, String, f32),
}

pub struct AppAudio {
    state: Mutex<AppState>,
    path: Option<PathBuf>,
    output: AppOutput,
}

/// The processes there are, each under the name of its app. Helpers the user
/// shared by themselves in `routes` stay apart.
fn processes(routes: &[AppRoute]) -> Vec<ProcessEntry> {
    let mut list = processes::snapshot();
    let kept = routes
        .iter()
        .filter(|r| r.enabled && same_app::hosted(&r.exe));
    same_app::fold(&mut list, &kept.map(|r| r.exe.clone()).collect());
    list
}

/// The process to record for `exe`: the top of the tree (the app's main
/// process, whose children often do the playing) that holds one of the
/// `playing` processes, else the first such top. Several separate trees of one
/// program (two windows of a terminal, say) are told apart this way.
fn root_of(list: &[ProcessEntry], exe: &str, playing: &[u32]) -> Option<u32> {
    let entry = |pid: u32| list.iter().find(|p| p.pid == pid);
    let top = |mut pid: u32| {
        // Bounded: a reused parent ID can make a loop.
        for _ in 0..64 {
            match entry(pid).and_then(|p| entry(p.parent)) {
                Some(parent) if parent.exe == exe && parent.pid != pid => pid = parent.pid,
                _ => break,
            }
        }
        pid
    };
    playing
        .iter()
        .filter(|&&pid| entry(pid).is_some_and(|p| p.exe == exe))
        .map(|&pid| top(pid))
        .next()
        .or_else(|| {
            list.iter()
                .filter(|p| p.exe == exe)
                .find(|p| entry(p.parent).is_none_or(|parent| parent.exe != exe))
                .map(|p| p.pid)
        })
}

/// When a process started, or `None` when Windows does not say.
pub(crate) fn started(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the handle is closed below; the times outlive the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let read = GetProcessTimes(process, created, exited, kernel, user);
        let _ = CloseHandle(process);
        read.ok()?;
    }
    Some(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Forgets the parent of each process above `pids` whose parent has ended and
/// left its ID to a newer process, which is no relative.
fn drop_false_parents(list: &mut [ProcessEntry], pids: impl Iterator<Item = u32>) {
    let mut seen: HashSet<u32> = HashSet::new();
    for mut pid in pids {
        while seen.insert(pid) {
            let Some(at) = list.iter().position(|p| p.pid == pid) else {
                break;
            };
            let parent = list[at].parent;
            if let (Some(own), Some(above)) = (started(pid), started(parent))
                && above > own
            {
                list[at].parent = 0;
                break;
            }
            pid = parent;
        }
    }
}

/// Whether `pid` is `top` or was started by it, directly or not.
fn is_within(list: &[ProcessEntry], mut pid: u32, top: u32) -> bool {
    // Bounded: a reused parent ID can make a loop.
    for _ in 0..64 {
        if pid == top {
            return true;
        }
        match list.iter().find(|p| p.pid == pid) {
            Some(process) if process.parent != pid => pid = process.parent,
            _ => return false,
        }
    }
    false
}

/// Where each shared app that runs plays, for `once`. `tops` has the top
/// process of each, whose recording has everything it started in it.
fn places(
    tops: &[(String, String, u32)],
    list: &[ProcessEntry],
    sessions: &[apps::AudioSession],
    own: u32,
    default: Option<&str>,
    defaults: &HashSet<String>,
) -> Vec<Place> {
    let devices = |top: u32, of: fn(&apps::AudioSession) -> &Vec<String>| {
        let mut found: Vec<String> = Vec::new();
        for session in sessions.iter().filter(|s| is_within(list, s.pid, top)) {
            for id in of(session) {
                if !found.contains(id) {
                    found.push(id.clone());
                }
            }
        }
        found
    };
    tops.iter()
        .map(|(exe, channel, top)| Place {
            exe: exe.clone(),
            channel: channel.clone(),
            devices: destination(
                devices(*top, |s| &s.devices),
                devices(*top, |s| &s.idle_devices),
                default,
                defaults,
            ),
            inside: tops
                .iter()
                .filter(|(_, _, outer)| outer != top && is_within(list, *top, *outer))
                .map(|(outer, ..)| outer.clone())
                .collect(),
            has_yap: is_within(list, own, *top),
        })
        .collect()
}

/// The processes of `exe` to change its output through: those with sound
/// open first (Windows keeps the choice only through one of them), then the
/// one recorded, then the rest. Empty when it isn't running.
fn candidates(
    list: &[ProcessEntry],
    sessions: &[apps::AudioSession],
    exe: &str,
    recorded: Option<u32>,
) -> Vec<u32> {
    let mut pids: Vec<u32> = Vec::new();
    let of_exe = |pid: u32| list.iter().any(|p| p.pid == pid && p.exe == exe);
    let ordered = sessions
        .iter()
        .filter(|s| s.active)
        .chain(sessions.iter().filter(|s| !s.active))
        .map(|s| s.pid)
        .chain(recorded)
        .chain(list.iter().filter(|p| p.exe == exe).map(|p| p.pid));
    for pid in ordered {
        if of_exe(pid) && !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    pids
}

/// A readable name for an executable: its file description, else its file name.
pub(crate) fn display_name(path: &str) -> String {
    let stem = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned());
    version_text(path, "FileDescription")
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| {
            let mut chars = stem.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or(stem.clone())
        })
}

/// One of the texts an executable has about itself.
pub(crate) fn version_text(path: &str, of: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows::core::HSTRING;
    let file = HSTRING::from(path);
    // SAFETY: the buffer is sized by GetFileVersionInfoSizeW and outlives every pointer into it.
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, None, size, data.as_mut_ptr().cast()).ok()?;
        let mut pointer = std::ptr::null_mut();
        let mut length = 0u32;
        if !VerQueryValueW(
            data.as_ptr().cast(),
            &HSTRING::from("\\VarFileInfo\\Translation"),
            &mut pointer,
            &mut length,
        )
        .as_bool()
            || length < 4
        {
            return None;
        }
        let words = std::slice::from_raw_parts(pointer.cast::<u16>(), 2);
        let query = format!("\\StringFileInfo\\{:04x}{:04x}\\{of}", words[0], words[1]);
        if !VerQueryValueW(
            data.as_ptr().cast(),
            &HSTRING::from(query),
            &mut pointer,
            &mut length,
        )
        .as_bool()
            || length == 0
        {
            return None;
        }
        let text = std::slice::from_raw_parts(pointer.cast::<u16>(), length as usize);
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end]).trim().to_owned())
    }
}

fn file_name(path: &str) -> String {
    let name = Path::new(path).file_name();
    name.map_or(String::new(), |name| name.to_string_lossy().to_lowercase())
}

/// Where the program of an app is that also has helpers.
fn main_path(list: &[ProcessEntry], exe: &str) -> Option<String> {
    let main = list.iter().find(|p| p.exe == exe && p.part.is_none())?;
    apps::process_image(main.pid)
}

/// yap's own processes never show as apps to add.
pub(crate) fn own(exe: &str) -> bool {
    matches!(exe, "yap.exe" | "yap-engine.exe")
}

impl AppAudio {
    pub fn open(path: Option<PathBuf>, output: AppOutput) -> Self {
        let routes = path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<AppRoute>>(&bytes).ok())
            .unwrap_or_default();
        Self {
            state: Mutex::new(AppState {
                routes,
                ..AppState::default()
            }),
            path,
            output,
        }
    }

    /// Taking apps off the speakers.
    pub fn output(&self) -> &AppOutput {
        &self.output
    }

    pub fn has_routes(&self) -> bool {
        lock(&self.state).routes.iter().any(|r| r.enabled)
    }

    /// Every app the user ever shared, in that order.
    pub fn routes(&self) -> Vec<AppRoute> {
        lock(&self.state).routes.clone()
    }

    fn save(&self, routes: &[AppRoute]) {
        if let Some(path) = &self.path
            && let Ok(text) = serde_json::to_vec_pretty(routes)
        {
            let temporary = path.with_extension("json.tmp");
            if std::fs::write(&temporary, text).is_ok() {
                let _ = std::fs::rename(&temporary, path);
            }
        }
    }

    /// Adds, changes or turns off the route for `exe`, then starts or stops
    /// its capture. `group` moves it to another app group ("" or the default
    /// group's ID for the default one).
    pub fn set(
        &self,
        exe: &str,
        name: Option<String>,
        enabled: Option<bool>,
        gain: Option<f32>,
        group: Option<String>,
        off_speakers: Option<bool>,
    ) -> Result<(), String> {
        let exe = exe.trim().to_lowercase();
        if exe.is_empty() || own(&exe) {
            return Err("choose another app".to_owned());
        }
        {
            let mut state = lock(&self.state);
            let known = state.names.get(&exe).cloned();
            let seen = state.paths.get(&exe).cloned();
            let index = match state.routes.iter().position(|r| r.exe == exe) {
                Some(index) => index,
                None => {
                    state.routes.push(AppRoute {
                        exe: exe.clone(),
                        name: name.clone().or(known).unwrap_or_else(|| exe.clone()),
                        enabled: false,
                        gain: 1.0,
                        path: None,
                        group: None,
                        off_speakers: false,
                    });
                    state.routes.len() - 1
                }
            };
            let route = &mut state.routes[index];
            if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
                route.name = name;
            }
            if let Some(enabled) = enabled {
                route.enabled = enabled;
            }
            if let Some(gain) = gain {
                route.gain = gain.clamp(0.0, 4.0);
            }
            if let Some(off) = off_speakers {
                route.off_speakers = off;
            }
            if seen.is_some() {
                route.path = seen;
            }
            let mut moved = false;
            if let Some(group) = group {
                let group = Some(group).filter(|g| !g.is_empty() && g != DEFAULT_GROUP);
                moved = route.group != group;
                route.group = group;
            }
            let route = route.clone();
            if moved && let Some(running) = state.running.remove(&exe) {
                // Recorded again into its new group's channel just below.
                Bus::get().detach(running.handle.key);
                drop(running);
            }
            if let Some(running) = state.running.get(&exe) {
                running.handle.set_gain(route.gain);
            }
            if !route.enabled {
                state.errors.remove(&exe);
            }
            let routes = state.routes.clone();
            drop(state);
            self.save(&routes);
        }
        self.reconcile();
        Ok(())
    }

    /// Moves the apps in group `id`, which is gone, back to the default group.
    pub fn forget_group(&self, id: &str) {
        let mut state = lock(&self.state);
        let mut moved = Vec::new();
        for route in &mut state.routes {
            if route.group.as_deref() == Some(id) {
                route.group = None;
                moved.push(route.exe.clone());
            }
        }
        if moved.is_empty() {
            return;
        }
        for exe in &moved {
            if let Some(running) = state.running.remove(exe) {
                Bus::get().detach(running.handle.key);
                drop(running);
            }
        }
        let routes = state.routes.clone();
        drop(state);
        self.save(&routes);
        self.reconcile();
    }

    /// Apps with a route that are a part of another app, and that app.
    pub fn helpers(&self) -> Vec<(String, String)> {
        let state = lock(&self.state);
        let path = |route: &AppRoute| {
            let seen = state.paths.get(&route.exe);
            seen.or(route.path.as_ref()).cloned()
        };
        let main_of = |part: &AppRoute| {
            let installed = path(part).and_then(|part| {
                let main =
                    |r: &&AppRoute| path(r).is_some_and(|main| same_app::is_part(&part, &main));
                Some(state.routes.iter().find(main)?.exe.clone())
            });
            installed.or_else(|| state.helpers.get(&part.exe).cloned())
        };
        let routes = state.routes.iter();
        routes
            .filter(|part| !(part.enabled && same_app::hosted(&part.exe)))
            .filter_map(|part| Some((part.exe.clone(), main_of(part)?)))
            .collect()
    }

    /// Makes the route of the helper `part` one of `main`, its app. Its
    /// recording stops: the app's has the helper's sound in it.
    pub fn take_in(&self, part: &str, main: &str) -> TakenIn {
        let mut state = lock(&self.state);
        let Some(index) = state.routes.iter().position(|r| r.exe == part) else {
            return TakenIn::Done;
        };
        let helper = state.routes.remove(index);
        state.helpers.remove(part);
        state.errors.remove(part);
        if let Some(running) = state.running.remove(part) {
            Bus::get().detach(running.handle.key);
            drop(running);
        }
        let path = state.paths.get(main).cloned();
        let mut taken = TakenIn::Done;
        match state.routes.iter_mut().find(|r| r.exe == main) {
            None => {
                let name = path
                    .as_deref()
                    .map_or_else(|| main.to_owned(), display_name);
                if let Some(id) = &helper.group {
                    taken = TakenIn::Renamed(id.clone(), name.clone());
                }
                let exe = main.to_owned();
                state.routes.insert(
                    index,
                    AppRoute {
                        exe,
                        name,
                        path,
                        ..helper
                    },
                );
            }
            Some(_) if !helper.enabled => {}
            Some(app) => match (&app.group, helper.group) {
                (Some(into), Some(from)) if app.enabled => {
                    if *into != from {
                        let by = helper.gain / app.gain.max(0.01);
                        taken = TakenIn::Merged(from, into.clone(), by);
                    }
                }
                (_, Some(from)) => {
                    taken = TakenIn::Renamed(from.clone(), app.name.clone());
                    app.enabled = true;
                    app.gain = helper.gain;
                    app.off_speakers = helper.off_speakers;
                    app.group = Some(from);
                }
                (_, None) => {
                    if !app.enabled {
                        app.gain = helper.gain;
                        app.group = None;
                    }
                    app.enabled = true;
                }
            },
        }
        if let TakenIn::Renamed(..) = taken
            && let Some(running) = state.running.remove(main)
        {
            // Recorded again into the channel it has now.
            Bus::get().detach(running.handle.key);
            drop(running);
        }
        let routes = state.routes.clone();
        drop(state);
        self.save(&routes);
        taken
    }

    /// Whether any app is shared.
    pub fn any_shared(&self) -> bool {
        lock(&self.state).routes.iter().any(|route| route.enabled)
    }

    /// Where the shared apps play now. Blocks on Windows' audio service for
    /// a few milliseconds.
    pub fn places(&self, default: Option<&str>) -> Result<Vec<Place>, String> {
        let mut sessions = apps::sessions()?;
        sessions.sort_by_key(|s| !s.active);
        let playing: Vec<u32> = sessions.iter().map(|s| s.pid).collect();
        let mut state = lock(&self.state);
        let mut list = processes(&state.routes);
        state.defaults.extend(default.map(str::to_owned));
        let tops: Vec<(String, String, u32)> = state
            .routes
            .iter()
            .filter(|route| route.enabled)
            .filter_map(|route| {
                let recorded = state.running.get(&route.exe).map(|running| running.pid);
                let top = recorded.or_else(|| root_of(&list, &route.exe, &playing))?;
                let channel = route.group.as_deref().unwrap_or(DEFAULT_GROUP);
                Some((route.exe.clone(), channel.to_owned(), top))
            })
            .collect();
        let own = std::process::id();
        drop_false_parents(
            &mut list,
            tops.iter()
                .map(|(.., top)| *top)
                .chain(playing.iter().copied())
                .chain([own]),
        );
        Ok(places(
            &tops,
            &list,
            &sessions,
            own,
            default,
            &state.defaults,
        ))
    }

    /// The processes to change an app's output through, those with sound open first.
    pub fn processes_of(&self, exe: &str) -> Vec<u32> {
        let sessions = apps::sessions().unwrap_or_default();
        let state = lock(&self.state);
        let recorded = state.running.get(exe).map(|r| r.pid);
        candidates(&processes(&state.routes), &sessions, exe, recorded)
    }

    /// Starts captures for routed apps that run, and stops the rest, then
    /// moves apps on or off the speakers to match. Blocks on Windows; call it
    /// away from the async runtime.
    pub fn reconcile(&self) {
        lock(&self.state)
            .ears
            .retain(|_, ear| ear.asked.elapsed() < LISTEN);
        self.reconcile_captures();
        if self.output.active() {
            self.output.sync(&self.output_views());
        }
    }

    /// Puts every app yap took off the speakers back; the engine is exiting.
    pub fn restore_outputs(&self) {
        if self.output.active() {
            self.output.restore_all(&self.output_views());
        }
    }

    /// Each routed or moved app: whether it should be off the speakers now
    /// (marked, and captured) and its processes, those with sound open first.
    fn output_views(&self) -> Vec<AppView> {
        let sessions = apps::sessions().unwrap_or_default();
        let state = lock(&self.state);
        let list = processes(&state.routes);
        let mut exes: Vec<String> = state.routes.iter().map(|r| r.exe.clone()).collect();
        for exe in self.output.changed() {
            if !exes.contains(&exe) {
                exes.push(exe);
            }
        }
        exes.into_iter()
            .map(|exe| {
                let route = state.routes.iter().find(|r| r.exe == exe);
                let running = state.running.get(&exe);
                let wanted =
                    route.is_some_and(|r| r.enabled && r.off_speakers) && running.is_some();
                AppView {
                    pids: candidates(&list, &sessions, &exe, running.map(|r| r.pid)),
                    exe,
                    wanted,
                }
            })
            .collect()
    }

    fn reconcile_captures(&self) {
        let bus = Bus::get();
        let rate = bus.rate();
        let mut state = lock(&self.state);
        let wanted: Vec<AppRoute> = state.routes.iter().filter(|r| r.enabled).cloned().collect();
        let list = if wanted.is_empty() && state.running.is_empty() {
            Vec::new()
        } else {
            processes(&state.routes)
        };
        state.note_helpers(&list);
        // Stop what is no longer wanted, runs at the old rate or has lost its app.
        let stale: Vec<String> = state
            .running
            .iter()
            .filter(|(exe, running)| {
                !wanted.iter().any(|r| {
                    &r.exe == *exe && group_key(r.group.as_deref()) == running.handle.channel
                }) || Some(running.handle.rate) != rate
                    || !running.capture.is_running()
                    || !list.iter().any(|p| p.pid == running.pid)
            })
            .map(|(exe, _)| exe.clone())
            .collect();
        for exe in stale {
            if let Some(running) = state.running.remove(&exe) {
                bus.detach(running.handle.key);
                drop(running);
            }
        }
        let Some(rate) = rate else { return };
        // Processes playing now, active ones first: they pick the tree to record.
        let mut playing: Vec<apps::AudioSession> =
            if wanted.iter().any(|r| !state.running.contains_key(&r.exe)) {
                apps::sessions().unwrap_or_default()
            } else {
                Vec::new()
            };
        playing.sort_by_key(|s| !s.active);
        let playing: Vec<u32> = playing.into_iter().map(|s| s.pid).collect();
        for route in wanted {
            if state.running.contains_key(&route.exe) {
                continue;
            }
            let Some(pid) = root_of(&list, &route.exe, &playing) else {
                state.errors.remove(&route.exe);
                continue;
            };
            let key = key(&format!("app:{}", route.exe));
            let channel = group_key(route.group.as_deref());
            let started = bus
                .attach_to(key, rate, channel, mix::SOURCE_TARGET_MS)
                .and_then(|(input, handle)| {
                    handle.set_gain(route.gain);
                    match AppCapture::start(pid, rate, input) {
                        Ok(capture) => Ok(Running {
                            capture,
                            handle,
                            pid,
                        }),
                        Err(error) => {
                            bus.detach(key);
                            Err(error)
                        }
                    }
                });
            match started {
                Ok(running) => {
                    state.errors.remove(&route.exe);
                    state.running.insert(route.exe.clone(), running);
                }
                Err(error) => {
                    state.errors.insert(route.exe.clone(), error);
                }
            }
        }
    }

    /// Apps that play sound now, then routed apps that do not, by name. With
    /// `listen`, yap hears each one for itself to tell which make a sound;
    /// Windows' own meters can show the whole device's level for every app.
    pub fn list(&self, listen: bool) -> Vec<AppInfo> {
        let sessions = apps::sessions().unwrap_or_default();
        let mut state = lock(&self.state);
        let list = processes(&state.routes);
        state.note_helpers(&list);
        let playing: Vec<u32> = sessions
            .iter()
            .filter(|s| s.active)
            .map(|s| s.pid)
            .collect();
        let mut found: Vec<AppInfo> = Vec::new();
        for session in sessions {
            let Some(path) = apps::process_image(session.pid) else {
                continue;
            };
            let entry = list.iter().find(|p| p.pid == session.pid);
            let exe = match entry {
                Some(entry) => entry.exe.clone(),
                None => file_name(&path),
            };
            if exe.is_empty() || own(&exe) {
                continue;
            }
            if let Some(known) = found.iter_mut().find(|a| a.exe == exe) {
                known.active |= session.active;
                known.audible |= session.audible;
                continue;
            }
            // A helper has the name and the icon of its app.
            let path = match entry {
                Some(ProcessEntry { part: Some(_), .. }) => main_path(&list, &exe).unwrap_or(path),
                _ => path,
            };
            let name = state
                .names
                .entry(exe.clone())
                .or_insert_with(|| display_name(&path))
                .clone();
            state.paths.insert(exe.clone(), path.clone());
            found.push(AppInfo {
                exe,
                name,
                running: true,
                active: session.active,
                audible: session.audible,
                enabled: false,
                gain: 1.0,
                capturing: false,
                error: None,
                level: 0.0,
                path: Some(path),
                group: None,
                off_speakers: false,
                speakers_off: false,
                output_error: None,
            });
        }
        for route in &state.routes {
            if !found.iter().any(|a| a.exe == route.exe) {
                found.push(AppInfo {
                    exe: route.exe.clone(),
                    name: route.name.clone(),
                    running: list.iter().any(|p| p.exe == route.exe),
                    active: false,
                    audible: false,
                    enabled: false,
                    gain: route.gain,
                    capturing: false,
                    error: None,
                    level: 0.0,
                    path: state
                        .paths
                        .get(&route.exe)
                        .cloned()
                        .or_else(|| route.path.clone()),
                    group: None,
                    off_speakers: false,
                    speakers_off: false,
                    output_error: None,
                });
            }
        }
        for app in &mut found {
            if let Some(route) = state.routes.iter().find(|r| r.exe == app.exe) {
                app.enabled = route.enabled;
                app.gain = route.gain;
                app.name.clone_from(&route.name);
                app.group.clone_from(&route.group);
                app.off_speakers = route.off_speakers;
            }
            app.speakers_off = self.output.is_moved(&app.exe);
            app.output_error = self.output.error(&app.exe);
            if let Some(running) = state.running.get(&app.exe) {
                app.capturing = true;
                app.level = running.handle.take_peak();
                if app.path.is_none() {
                    app.path = apps::process_image(running.pid);
                }
                app.audible = app.level > apps::SILENCE;
                state.ears.remove(&app.exe);
            }
            app.error = state.errors.get(&app.exe).cloned();
            if app.capturing {
                continue;
            }
            if listen
                && app.active
                && let Some(pid) = root_of(&list, &app.exe, &playing)
            {
                let known = state.ears.get_mut(&app.exe).filter(|ear| ear.pid == pid);
                if let Some(ear) = known {
                    ear.asked = Instant::now();
                } else {
                    let ear = Ear {
                        ear: AppEar::open(pid),
                        pid,
                        asked: Instant::now(),
                    };
                    state.ears.insert(app.exe.clone(), ear);
                }
            }
            if let Some(Ear { ear, .. }) = state.ears.get(&app.exe)
                && ear.works()
            {
                app.audible = ear.take_peak() > apps::SILENCE;
            }
        }
        // A steady order: apps that run, by name, then routed apps that do not.
        // Sorting by what plays would move rows under the pointer.
        found.sort_by(|a, b| {
            b.running
                .cmp(&a.running)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(tag: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&tag.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        let block = channels * bits / 8;
        bytes.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
        bytes.extend_from_slice(&block.to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"LIST\x04\0\0\0abcd");
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn reads_pcm_and_float_wav() {
        let data: Vec<u8> = [16_384i16, -16_384]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let (rate, samples) = read_wav(&wav(1, 1, 48_000, 16, &data)).unwrap();
        assert_eq!(rate, 48_000);
        assert_eq!(samples, vec![0.5, 0.5, -0.5, -0.5]);
        let data: Vec<u8> = [0.25f32, -0.75]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let (rate, samples) = read_wav(&wav(3, 2, 44_100, 32, &data)).unwrap();
        assert_eq!(rate, 44_100);
        assert_eq!(samples, vec![0.25, -0.75]);
        let data = [0x00, 0x00, 0x40];
        let (_, samples) = read_wav(&wav(1, 1, 48_000, 24, &data)).unwrap();
        assert_eq!(samples, vec![0.5, 0.5]);
        assert!(read_wav(b"RIFF\0\0\0\0AVI ").is_err());
        assert!(read_wav(&wav(2, 1, 48_000, 4, &[0, 0])).is_err());
    }

    fn cached(seconds: usize, used: Instant) -> Cached {
        Cached {
            modified: None,
            clip: Clip {
                rate: 48_000,
                samples: vec![0.0; seconds * 96_000].into(),
            },
            used,
        }
    }

    #[test]
    fn decoded_sounds_stay_within_their_memory() {
        let start = Instant::now();
        let mut cache = HashMap::new();
        // More plays than would ever fit, each trimmed like a real one.
        for n in 0..200u32 {
            let now = start + Duration::from_secs(n.into());
            cache.insert(PathBuf::from(format!("{n}.wav")), cached(5, now));
            trim(&mut cache, now);
            assert!(cache.values().map(Cached::bytes).sum::<usize>() <= KEPT_BYTES);
        }
        // The newest are the ones that stayed.
        assert_eq!(cache.len(), KEPT_BYTES / (5 * 96_000 * 4));
        assert!(cache.contains_key(Path::new("199.wav")));
        assert!(!cache.contains_key(Path::new("0.wav")));
        // A long one takes the room of the rest and stays itself.
        let now = start + Duration::from_secs(201);
        cache.insert("long.wav".into(), cached(90, now));
        trim(&mut cache, now);
        assert_eq!(cache.len(), 1);
        trim(&mut cache, now + KEPT_FOR);
        assert!(cache.is_empty(), "nothing stays that is not played");
    }

    #[test]
    fn a_sound_is_kept_once_and_read_again_for_another_rate() {
        let data: Vec<u8> = (0..4800i16).flat_map(i16::to_le_bytes).collect();
        let path = std::env::temp_dir().join(format!("yap-clip-{}.wav", std::process::id()));
        std::fs::write(&path, wav(1, 2, 48_000, 16, &data)).unwrap();
        let sounds = Sounds::default();
        let first = sounds.clip(&path, 48_000).unwrap();
        let again = sounds.clip(&path, 48_000).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first.samples, &again.samples));
        let other = sounds.clip(&path, 96_000).unwrap();
        assert_eq!((other.rate, other.frames()), (96_000, 4800));
        assert_eq!(lock(&sounds.cache).len(), 1);
        // The old one is only held by who still has it.
        drop(again);
        assert_eq!(std::sync::Arc::strong_count(&first.samples), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn keys_are_stable_and_never_zero() {
        assert_eq!(key("a"), key("a"));
        assert_ne!(key("a"), key("b"));
        assert_ne!(key(""), 0);
    }

    #[test]
    fn output_changes_go_through_processes_with_sound_first() {
        let entry = |pid, parent, exe: &str| ProcessEntry {
            pid,
            parent,
            exe: exe.into(),
            part: None,
        };
        let list = vec![
            entry(1, 0, "explorer.exe"),
            entry(10, 1, "spotify.exe"),
            entry(11, 10, "spotify.exe"),
            entry(12, 10, "spotify.exe"),
            entry(20, 1, "game.exe"),
        ];
        let session = |pid, active| apps::AudioSession {
            pid,
            active,
            audible: active,
            devices: Vec::new(),
            idle_devices: Vec::new(),
        };
        let sessions = [session(20, true), session(11, false), session(12, true)];
        assert_eq!(
            candidates(&list, &sessions, "spotify.exe", Some(10)),
            vec![12, 11, 10]
        );
        assert_eq!(
            candidates(&list, &[], "spotify.exe", None),
            vec![10, 11, 12]
        );
        assert!(candidates(&list, &sessions, "closed.exe", None).is_empty());
    }

    #[test]
    fn a_recording_has_what_the_app_started_in_it() {
        let entry = |pid, parent, exe: &str| ProcessEntry {
            pid,
            parent,
            exe: exe.into(),
            part: None,
        };
        // The way Discord plays: from a helper with a name of its own.
        let list = [
            entry(1, 0, "explorer.exe"),
            entry(10, 1, "discord.exe"),
            entry(11, 10, "discord.exe"),
            entry(12, 11, "discord_media.exe"),
            entry(20, 1, "chrome.exe"),
            entry(21, 20, "yap-engine.exe"),
            // Loops back on itself, as reused process IDs can.
            entry(30, 31, "a.exe"),
            entry(31, 30, "b.exe"),
        ];
        let session = |pid, playing: &[&str], idle: &[&str]| apps::AudioSession {
            pid,
            active: !playing.is_empty(),
            audible: false,
            devices: playing.iter().map(|d| (*d).to_owned()).collect(),
            idle_devices: idle.iter().map(|d| (*d).to_owned()).collect(),
        };
        let sessions = [session(12, &["phones"], &[]), session(20, &[], &["cable"])];
        let top = |exe: &str, pid| (exe.to_owned(), format!("channel of {exe}"), pid);
        let tops = [
            top("discord.exe", 10),
            top("discord_media.exe", 12),
            top("chrome.exe", 20),
        ];
        let found = places(
            &tops,
            &list,
            &sessions,
            21,
            Some("speakers"),
            &HashSet::new(),
        );
        assert_eq!(found[0].devices, ["phones"], "its helper plays there");
        assert!(found[0].inside.is_empty() && !found[0].has_yap);
        assert_eq!(found[1].inside, ["discord.exe"]);
        assert_eq!(found[2].devices, ["cable"]);
        assert!(found[2].has_yap);
        assert!(!is_within(&list, 30, 1));
    }

    #[test]
    fn routes_from_before_keep_their_speakers() {
        let route: AppRoute =
            serde_json::from_str(r#"{"exe":"a.exe","name":"A","enabled":true}"#).unwrap();
        assert!(!route.off_speakers);
        // Not written while off, so older engines read the file as before.
        assert!(
            !serde_json::to_string(&route)
                .unwrap()
                .contains("offSpeakers")
        );
    }

    #[test]
    fn the_root_process_holds_the_tree() {
        let list = vec![
            ProcessEntry {
                pid: 1,
                parent: 0,
                exe: "explorer.exe".into(),
                part: None,
            },
            ProcessEntry {
                pid: 10,
                parent: 1,
                exe: "spotify.exe".into(),
                part: None,
            },
            ProcessEntry {
                pid: 11,
                parent: 10,
                exe: "spotify.exe".into(),
                part: None,
            },
            ProcessEntry {
                pid: 12,
                parent: 10,
                exe: "spotify.exe".into(),
                part: None,
            },
        ];
        assert_eq!(root_of(&list, "spotify.exe", &[]), Some(10));
        assert_eq!(root_of(&list, "spotify.exe", &[12]), Some(10));
        assert_eq!(root_of(&list, "discord.exe", &[]), None);
        // Two separate trees of one program: the one that plays wins.
        let list = vec![
            ProcessEntry {
                pid: 1,
                parent: 0,
                exe: "explorer.exe".into(),
                part: None,
            },
            ProcessEntry {
                pid: 20,
                parent: 1,
                exe: "pwsh.exe".into(),
                part: None,
            },
            ProcessEntry {
                pid: 30,
                parent: 1,
                exe: "pwsh.exe".into(),
                part: None,
            },
            ProcessEntry {
                pid: 31,
                parent: 30,
                exe: "pwsh.exe".into(),
                part: None,
            },
        ];
        assert_eq!(root_of(&list, "pwsh.exe", &[]), Some(20));
        assert_eq!(root_of(&list, "pwsh.exe", &[31]), Some(30));
    }
}
