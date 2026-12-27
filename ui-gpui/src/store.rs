//! What yap keeps in `%APPDATA%\MicChain`, shared with the WinUI app: ui.json,
//! the soundboard folder and the plugin scan. Keys this app does not know are
//! left as they are.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use windows::Win32::Media::MediaFoundation::{
    IMFSourceReader, MF_API_VERSION, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READERF_ENDOFSTREAM, MFAudioFormat_PCM,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFSTARTUP_FULL, MFStartup,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::core::{GUID, HSTRING};

pub fn data_folder() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("MicChain")
}

/// Writes through a temporary file, so a crash never leaves half a file.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let mut file = fs::File::create(&temporary)?;
    io::Write::write_all(&mut file, text.as_bytes())?;
    // On disk before the name is, so a power cut leaves one of the two whole.
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// Files to write, and whether one is being written.
#[derive(Default)]
struct Saving {
    waiting: Vec<(PathBuf, String)>,
    writing: bool,
}

static SAVING: (Mutex<Saving>, Condvar) = (
    Mutex::new(Saving {
        waiting: Vec::new(),
        writing: false,
    }),
    Condvar::new(),
);

/// Writes a file away from the window's thread: on a busy disk it can take
/// seconds, during which the window would be frozen.
fn write_soon(path: PathBuf, text: String) {
    static WRITER: Once = Once::new();
    let (saving, changed) = &SAVING;
    WRITER.call_once(|| {
        std::thread::spawn(|| {
            let (saving, changed) = &SAVING;
            let mut state = saving.lock().unwrap();
            loop {
                if state.waiting.is_empty() {
                    state = changed.wait(state).unwrap();
                    continue;
                }
                let (path, text) = state.waiting.remove(0);
                state.writing = true;
                drop(state);
                let _ = write_atomic(&path, &text);
                state = saving.lock().unwrap();
                state.writing = false;
                changed.notify_all();
            }
        });
    });
    let mut state = saving.lock().unwrap();
    // Only the newest content of a file matters.
    state.waiting.retain(|(other, _)| *other != path);
    state.waiting.push((path, text));
    changed.notify_all();
}

/// Waits for the files to be written, before yap exits.
pub fn flush() {
    let (saving, changed) = &SAVING;
    let state = saving.lock().unwrap();
    let _ = changed.wait_timeout_while(state, Duration::from_secs(5), |state| {
        state.writing || !state.waiting.is_empty()
    });
}

/// A random-enough 32-digit ID for sounds and plugin instances.
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || {
        // Each RandomState has its own random keys.
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        hasher.finish()
    };
    format!("{:016x}{:016x}", part(), part())
}

/// ui.json.
pub struct Prefs {
    values: Map<String, Value>,
    /// Off for test runs, which must not touch the user's settings.
    persist: bool,
}

impl Prefs {
    fn path() -> PathBuf {
        data_folder().join("ui.json")
    }

    pub fn load(persist: bool) -> Self {
        let text = fs::read_to_string(Self::path());
        // Every yap leaves a ui.json, so none means this is the first run.
        let first_run = matches!(&text, Err(error) if error.kind() == io::ErrorKind::NotFound);
        let mut values: Map<String, Value> = text
            .ok()
            .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        if first_run {
            values.insert("SetupGuideSeen".into(), json!(false));
        }
        Self { values, persist }
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.values.get(key).and_then(Value::as_str)
    }

    pub fn flag(&self, key: &str, default: bool) -> bool {
        self.values
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        self.values.get(key).and_then(Value::as_f64)
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if self.values.get(key) == Some(&value) {
            return;
        }
        self.values.insert(key.into(), value);
        if self.persist {
            write_soon(Self::path(), Value::Object(self.values.clone()).to_string());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundClip {
    pub id: String,
    pub name: String,
    pub file: String,
    pub duration_ms: f64,
    #[serde(default)]
    pub start_ms: f64,
    #[serde(default)]
    pub end_ms: Option<f64>,
    #[serde(default = "unity")]
    pub volume: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

fn unity() -> f64 {
    1.0
}

impl SoundClip {
    pub fn end(&self) -> f64 {
        self.end_ms
            .unwrap_or(self.duration_ms)
            .clamp(0.0, self.duration_ms)
    }

    pub fn length_ms(&self) -> f64 {
        (self.end() - self.start_ms.min(self.end())).max(0.0)
    }
}

/// Pad colours: name, pad fill (white text stays readable on it) and swatch.
pub const PAD_COLORS: [(&str, u32, u32); 8] = [
    ("Red", 0x903343, 0xFF6B77),
    ("Orange", 0x89441F, 0xFF994D),
    ("Yellow", 0x73570E, 0xFFD34D),
    ("Green", 0x24643D, 0x72D987),
    ("Teal", 0x146266, 0x42D7CA),
    ("Blue", 0x294F92, 0x64AAFF),
    ("Purple", 0x604095, 0xBB94FF),
    ("Pink", 0x88345F, 0xFF83C5),
];

pub const MAX_SOUNDS: usize = 96;
pub const SOUND_EXTENSIONS: [&str; 15] = [
    "wav", "mp3", "m4a", "aac", "wma", "flac", "ogg", "opus", "mp4", "m4v", "mov", "mkv", "webm",
    "avi", "wmv",
];

#[derive(Default, Serialize, Deserialize)]
struct SoundboardDocument {
    #[serde(default)]
    sounds: Vec<SoundClip>,
    #[serde(default = "unity")]
    volume: f64,
}

pub struct Soundboard {
    pub folder: PathBuf,
    pub clips: Vec<SoundClip>,
    pub volume: f32,
    /// Which pictures are there, and when that was looked up.
    pictures: RefCell<HashMap<String, (Instant, bool)>>,
}

impl Soundboard {
    /// The picture of a sound, if its file is there. Every pad asks in every
    /// frame, so the disk is only looked at now and then.
    pub fn picture_of(&self, clip: &SoundClip) -> Option<PathBuf> {
        const FRESH: Duration = Duration::from_secs(2);
        let name = clip.image.as_ref()?;
        let file = self.folder.join(name);
        let mut known = self.pictures.borrow_mut();
        let there = match known.get(name) {
            Some((at, there)) if at.elapsed() < FRESH => *there,
            _ => {
                let there = file.is_file();
                known.insert(name.clone(), (Instant::now(), there));
                there
            }
        };
        there.then_some(file)
    }

    pub fn load() -> Self {
        let folder = data_folder().join("Soundboard");
        let document: SoundboardDocument = fs::read_to_string(folder.join("soundboard.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or(SoundboardDocument {
                sounds: Vec::new(),
                volume: 1.0,
            });
        let clips = document
            .sounds
            .into_iter()
            .filter(|clip| !clip.id.is_empty() && folder.join(&clip.file).is_file())
            .collect();
        Self {
            folder,
            clips,
            volume: document.volume.clamp(0.0, 2.0) as f32,
            pictures: RefCell::default(),
        }
    }

    pub fn save(&self) {
        let document = SoundboardDocument {
            sounds: self.clips.clone(),
            volume: f64::from(self.volume),
        };
        if let Ok(text) = serde_json::to_string_pretty(&document) {
            write_soon(self.folder.join("soundboard.json"), text);
        }
    }

    pub fn clip_mut(&mut self, id: &str) -> Option<&mut SoundClip> {
        self.clips.iter_mut().find(|clip| clip.id == id)
    }

    pub fn clip(&self, id: &str) -> Option<&SoundClip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    pub fn path_of(&self, clip: &SoundClip) -> PathBuf {
        self.folder.join(&clip.file)
    }

    pub fn remove(&mut self, id: &str) {
        let Some(index) = self.clips.iter().position(|clip| clip.id == id) else {
            return;
        };
        let clip = self.clips.remove(index);
        self.save();
        for file in [Some(clip.file), clip.image].into_iter().flatten() {
            self.discard(&file);
        }
    }

    /// Another sound from the same track, trimmed as this one is now. It
    /// shares the track's file, so the whole track stays on disk once and
    /// either sound can be trimmed again, or cut differently later.
    pub fn duplicate(&mut self, id: &str) -> Option<SoundClip> {
        let index = self.clips.iter().position(|clip| clip.id == id)?;
        if self.clips.len() >= MAX_SOUNDS {
            return None;
        }
        let mut clip = self.clips[index].clone();
        clip.id = new_id();
        clip.name = another_name(&clip.name, &self.clips);
        self.clips.insert(index + 1, clip.clone());
        self.save();
        Some(clip)
    }

    /// Deletes a file of a sound once no sound uses it: sounds cut from one
    /// track share its file. Only those inside the folder are ours.
    pub fn discard(&self, file: &str) {
        let used = self
            .clips
            .iter()
            .any(|clip| clip.file == file || clip.image.as_deref() == Some(file));
        if !used && Path::new(file).file_name().is_some_and(|name| name == file) {
            let _ = fs::remove_file(self.folder.join(file));
        }
    }

    pub fn sort_by_color(&mut self) {
        self.clips.sort_by_key(|clip| {
            clip.color
                .as_deref()
                .and_then(|name| {
                    PAD_COLORS
                        .iter()
                        .position(|c| c.0.eq_ignore_ascii_case(name))
                })
                .unwrap_or(PAD_COLORS.len())
        });
        self.save();
    }
}

/// `name` with the first free number after it: "Horn", "Horn 2", "Horn 3".
fn another_name(name: &str, clips: &[SoundClip]) -> String {
    let base = name
        .rsplit_once(' ')
        .and_then(|(stem, last)| last.parse::<u32>().ok().map(|_| stem))
        .unwrap_or(name);
    (2..)
        .map(|number| format!("{base} {number}"))
        .find(|name| clips.iter().all(|clip| clip.name != *name))
        .unwrap_or_else(|| format!("{base} 2"))
}

/// A sound's name from its file name.
fn name_for(path: &Path) -> String {
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['_', '-'], " ");
    let name: String = stem
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(48)
        .collect();
    if name.is_empty() {
        "Sound".into()
    } else {
        name
    }
}

/// Converts any audio or video file Windows can decode to a 16-bit WAV in
/// `folder`. Slow: run it off the UI thread.
pub fn import_sound(folder: &Path, source: &Path) -> Result<SoundClip, String> {
    import_part(folder, source, 0.0, None)
}

/// Writes 16-bit or float samples as a WAV. `format` is the body of its "fmt "
/// chunk, 16 bytes long.
fn wav(format: &[u8; 16], samples: &[u8]) -> Vec<u8> {
    let mut wav = Vec::with_capacity(samples.len() + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(samples.len() as u32 + 36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(format);
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(samples);
    wav
}

/// The format and the samples of a WAV.
fn read_wav(bytes: &[u8]) -> Option<([u8; 16], &[u8])> {
    let mut format = None;
    let mut at = 12;
    loop {
        let size = u32::from_le_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let body = at + 8;
        match &bytes[at..at + 4] {
            b"fmt " => format = Some(bytes.get(body..body + 16)?.try_into().ok()?),
            b"data" => {
                let end = bytes.len().min(body.saturating_add(size));
                return Some((format?, &bytes[body..end]));
            }
            _ => {}
        }
        at = body.checked_add(size)?.checked_add(size & 1)?;
    }
}

/// Keeps only the part of a sound that plays, in a new file. Gives that file
/// and how long it is. Slow for a long one: run it off the UI thread.
pub fn cut_sound(folder: &Path, clip: &SoundClip) -> Result<(String, f64), String> {
    let bytes = fs::read(folder.join(&clip.file)).map_err(|error| error.to_string())?;
    let unreadable = || format!("yap can't cut {}.", clip.name);
    let (format, samples) = read_wav(&bytes).ok_or_else(unreadable)?;
    let rate = u32::from_le_bytes([format[4], format[5], format[6], format[7]]);
    let frame = usize::from(u16::from_le_bytes([format[12], format[13]]));
    if rate == 0 || frame == 0 {
        return Err(unreadable());
    }
    let place = |ms: f64| {
        let frames = (ms / 1000.0 * f64::from(rate)).round() as usize;
        (frames * frame).min(samples.len() / frame * frame)
    };
    let part = &samples[place(clip.start_ms)..place(clip.end()).max(place(clip.start_ms))];
    if part.is_empty() {
        return Err(unreadable());
    }
    let file = format!("{}.wav", new_id());
    fs::write(folder.join(&file), wav(&format, part)).map_err(|error| error.to_string())?;
    let length = (part.len() / frame) as f64 * 1000.0 / f64::from(rate);
    Ok((file, length))
}

/// [`import_sound`], from `from` seconds on, with a name of its own unless it
/// is empty. Ten minutes are the most that is kept.
pub fn import_part(
    folder: &Path,
    source: &Path,
    from: f64,
    name: Option<&str>,
) -> Result<SoundClip, String> {
    let shown = source
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (rate, channels, pcm) = decode(source, from).map_err(|_| {
        if from > 0.0 {
            "There is no sound from there on.".into()
        } else {
            format!("Windows can't read {shown}.")
        }
    })?;
    let frame = usize::from(channels) * 2;
    if frame == 0 || pcm.len() < frame {
        return Err(if from > 0.0 {
            "There is no sound from there on.".into()
        } else {
            format!("{shown} has no sound.")
        });
    }
    let id = new_id();
    let file = format!("{id}.wav");
    let mut format = [0; 16];
    format[0..2].copy_from_slice(&1u16.to_le_bytes());
    format[2..4].copy_from_slice(&channels.to_le_bytes());
    format[4..8].copy_from_slice(&rate.to_le_bytes());
    format[8..12].copy_from_slice(&(rate * frame as u32).to_le_bytes());
    format[12..14].copy_from_slice(&(frame as u16).to_le_bytes());
    format[14..16].copy_from_slice(&16u16.to_le_bytes());
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(folder.join(&file), wav(&format, &pcm)))
        .map_err(|error| format!("Couldn't save {shown}: {error}"))?;
    Ok(SoundClip {
        id,
        name: match name.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => name.chars().take(80).collect(),
            None => name_for(source),
        },
        file,
        duration_ms: (pcm.len() / frame) as f64 * 1000.0 / f64::from(rate),
        start_ms: 0.0,
        end_ms: None,
        volume: 1.0,
        image: None,
        color: None,
    })
}

/// Decodes the first audio track to 16-bit PCM with Media Foundation, from
/// `from` seconds on.
fn decode(source: &Path, from: f64) -> windows::core::Result<(u32, u16, Vec<u8>)> {
    // Ten minutes of 48 kHz stereo; a pad needs far less.
    const LIMIT: usize = 48_000 * 4 * 600;
    let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    // SAFETY: plain COM calls on objects owned here; each locked buffer is
    // copied within its reported length and unlocked before release.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_API_VERSION, MFSTARTUP_FULL)?;
        let reader: IMFSourceReader =
            MFCreateSourceReaderFromURL(&HSTRING::from(source.as_os_str()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(audio, true)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        wanted.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        reader.SetCurrentMediaType(audio, None, &wanted)?;
        let actual = reader.GetCurrentMediaType(audio)?;
        let rate = actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let channels = actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as u16;
        if from > 0.0 {
            // In steps of 100 ns.
            let place = PROPVARIANT::from((from * 1e7) as i64);
            reader.SetCurrentPosition(&GUID::zeroed(), &place)?;
        }
        let mut pcm = Vec::new();
        while pcm.len() < LIMIT {
            let mut flags = 0u32;
            let mut sample = None;
            reader.ReadSample(audio, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let mut data = std::ptr::null_mut();
                let mut length = 0u32;
                buffer.Lock(&mut data, None, Some(&mut length))?;
                pcm.extend_from_slice(std::slice::from_raw_parts(data, length as usize));
                buffer.Unlock()?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok((rate, channels, pcm))
    }
}

/// The loudest sample in each of `buckets` slices of a 16-bit or float WAV, 0
/// to 1. Slow for a long one.
pub fn wave_peaks(path: &Path, buckets: usize) -> Vec<f32> {
    let bytes = fs::read(path).unwrap_or_default();
    let mut peaks = vec![0.0f32; buckets];
    let Some((format, samples)) = read_wav(&bytes) else {
        return peaks;
    };
    let width = usize::from(u16::from_le_bytes([format[14], format[15]]) / 8);
    if !matches!(width, 2 | 4) || samples.len() < width {
        return peaks;
    }
    let count = samples.len() / width;
    for (i, sample) in samples.chunks_exact(width).enumerate() {
        let value = if width == 2 {
            f32::from(i16::from_le_bytes([sample[0], sample[1]])) / 32768.0
        } else {
            f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]])
        };
        let slot = &mut peaks[(i * buckets / count).min(buckets - 1)];
        *slot = slot.max(value.abs().min(1.0));
    }
    peaks
}

/// An effect found by a plugin scan (plugin-scan.json).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntry {
    pub path: String,
    pub class_id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub sub_categories: String,
    /// Empty in lists from before yap kept it.
    #[serde(default)]
    pub version: String,
}

/// One scanned file (plugin-scan-cache.json).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScannedFile {
    bundle: String,
    stamp: String,
    effects: Vec<PluginEntry>,
    problem: Option<String>,
}

/// A file of the data folder, or `None` when it is missing or broken.
pub fn read_data<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    let text = fs::read_to_string(data_folder().join(name)).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

pub fn write_data(name: &str, value: &Value) {
    write_soon(data_folder().join(name), format!("{value:#}"));
}

pub fn write_theme_file(path: PathBuf, text: String) {
    write_soon(path, text);
}

pub fn plugin_folders(extra: &str) -> Vec<PathBuf> {
    let programs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default());
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
    let mut folders = vec![
        local.join(r"Programs\Common\VST3"),
        programs.join(r"Common Files\VST3"),
        programs.join("VSTPlugins"),
        programs.join(r"Steinberg\VSTPlugins"),
        programs.join(r"Common Files\VST2"),
        programs.join(r"Common Files\Steinberg\VST2"),
    ];
    folders.extend(
        extra
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from),
    );
    folders
}

fn find_plugins(folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let extension = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        // A .vst3 is a file, or a bundle folder that is one plugin.
        if extension == "vst3" || (extension == "dll" && path.is_file()) {
            found.push(path);
        } else if depth > 0 && path.is_dir() {
            find_plugins(&path, depth - 1, found);
        }
    }
}

/// Size, time (in .NET ticks, as the WinUI app writes them) and name of the
/// module a bundle loads; `None` for a leftover folder without one.
fn stamp(bundle: &Path) -> Option<String> {
    let module = if bundle.is_file() {
        bundle.to_owned()
    } else {
        fs::read_dir(bundle.join(r"Contents\x86_64-win"))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("vst3"))
            })?
    };
    let meta = fs::metadata(&module).ok()?;
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let ticks = 621_355_968_000_000_000u128 + since.as_nanos() / 100;
    Some(format!(
        "{}:{ticks}:{}",
        meta.len(),
        module.file_name()?.to_string_lossy()
    ))
}

/// Looks for new and changed plugins. Each file is opened in its own engine
/// process, so a plugin that crashes cannot take yap down. Slow: run it off
/// the UI thread. Returns how many effects were found.
pub fn scan_plugins(
    engine: &Path,
    extra: &str,
    progress: impl Fn(String),
) -> Result<usize, String> {
    let cache_path = data_folder().join("plugin-scan-cache.json");
    let cache: Vec<ScannedFile> = fs::read_to_string(&cache_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let mut files = Vec::new();
    for folder in plugin_folders(extra) {
        find_plugins(&folder, 6, &mut files);
    }
    files.sort();
    files.dedup();
    let total = files.len();
    let mut items = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let Some(stamp) = stamp(file) else { continue };
        let bundle = file.to_string_lossy().into_owned();
        if let Some(known) = cache.iter().find(|c| {
            c.stamp == stamp && c.problem.is_none() && c.bundle.eq_ignore_ascii_case(&bundle)
        }) {
            items.push(known.clone());
            continue;
        }
        progress(format!(
            "{} of {total}: {}",
            index + 1,
            file.file_name().unwrap_or_default().to_string_lossy()
        ));
        let (effects, problem) = match inspect(engine, file) {
            Ok(report) => (effects_in(&bundle, &report), None),
            Err(error) => (Vec::new(), Some(error)),
        };
        items.push(ScannedFile {
            bundle,
            stamp,
            effects,
            problem,
        });
    }
    let effects: Vec<&PluginEntry> = items.iter().flat_map(|item| &item.effects).collect();
    let save = |path: &Path, value: Value| {
        write_atomic(path, &format!("{value:#}"))
            .map_err(|e| format!("Couldn't save the plugin list: {e}"))
    };
    save(&cache_path, json!(items))?;
    save(&data_folder().join("plugin-scan.json"), json!(effects))?;
    Ok(effects.len())
}

fn inspect(engine: &Path, file: &Path) -> Result<Value, String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    let mut child = Command::new(engine)
        .arg("--inspect-vst3")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdout = child.stdout.take().ok_or("no output")?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("did not answer in 30 seconds".into());
            }
        }
    };
    let text = reader.join().unwrap_or_default();
    if !status.success() {
        return Err(format!("could not be opened ({status})"));
    }
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

fn effects_in(bundle: &str, report: &Value) -> Vec<PluginEntry> {
    let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().trim().to_owned();
    let factory_vendor = text(report, "vendor");
    let classes = report["classes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    classes
        .iter()
        .filter(|class| class["category"] == "Audio Module Class")
        .map(|class| {
            let vendor = text(class, "vendor");
            PluginEntry {
                path: bundle.into(),
                class_id: text(class, "id"),
                name: text(class, "name"),
                vendor: if vendor.is_empty() {
                    factory_vendor.clone()
                } else {
                    vendor
                },
                sub_categories: text(class, "subCategories"),
                version: text(class, "version"),
            }
        })
        .filter(|entry| {
            // yap processes a microphone: a plugin needs an audio input.
            let has = |part: &str| {
                entry
                    .sub_categories
                    .split('|')
                    .any(|p| p.trim().eq_ignore_ascii_case(part))
            };
            !has("Instrument") || has("Fx")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_file_names() {
        assert_eq!(
            name_for(Path::new(r"C:\a\air_horn--loud.mp3")),
            "air horn loud"
        );
        assert_eq!(name_for(Path::new("--.wav")), "Sound");
    }

    #[test]
    fn another_sound_shares_the_track_and_its_file_outlives_one_of_them() {
        let folder = std::env::temp_dir().join(format!("yap-gpui-{}", new_id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("track.wav"), b"not read here").unwrap();
        let clip = |id: &str, name: &str| SoundClip {
            id: id.into(),
            name: name.into(),
            file: "track.wav".into(),
            duration_ms: 60_000.0,
            start_ms: 1_000.0,
            end_ms: Some(2_000.0),
            volume: 1.0,
            image: None,
            color: None,
        };
        let mut board = Soundboard {
            folder: folder.clone(),
            clips: vec![clip("a", "Song"), clip("b", "Song 2")],
            volume: 1.0,
            pictures: RefCell::default(),
        };
        // The whole track, the same trim, a name of its own.
        let made = board.duplicate("a").unwrap();
        assert_eq!(made.name, "Song 3");
        assert_eq!(made.file, "track.wav");
        assert_eq!((made.start_ms, made.end_ms), (1_000.0, Some(2_000.0)));
        // Deleting sounds cut from it keeps the track until the last goes.
        board.remove("a");
        board.remove(&made.id);
        assert!(folder.join("track.wav").is_file());
        board.remove("b");
        assert!(!folder.join("track.wav").exists());
        // The list of sounds is written on a thread of its own.
        flush();
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn imports_a_wav_and_reads_its_peaks() {
        let folder = std::env::temp_dir().join(format!("yap-gpui-{}", new_id()));
        fs::create_dir_all(&folder).unwrap();
        // Half a second of mono at 48 kHz: silence, then half scale.
        let samples: Vec<u8> = (0..24_000)
            .flat_map(|i| (if i < 12_000 { 0i16 } else { 16_384 }).to_le_bytes())
            .collect();
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        wav[4..8].copy_from_slice(&(samples.len() as u32 + 36).to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&96_000u32.to_le_bytes());
        wav.extend_from_slice(b"\x02\0\x10\0data");
        wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(&samples);
        let source = folder.join("my_sound.wav");
        fs::write(&source, wav).unwrap();

        let clip = import_sound(&folder, &source).unwrap();
        assert_eq!(clip.name, "my sound");
        assert!(
            (clip.duration_ms - 500.0).abs() < 1.0,
            "{}",
            clip.duration_ms
        );
        let peaks = wave_peaks(&folder.join(&clip.file), 4);
        assert!(
            peaks[0] < 0.01 && (peaks[3] - 0.5).abs() < 0.01,
            "{peaks:?}"
        );
        assert!(import_sound(&folder, &folder.join("missing.mp3")).is_err());

        // Only its second half, under a name of its own.
        let late = import_part(&folder, &source, 0.25, Some(" Loud ")).unwrap();
        assert_eq!(late.name, "Loud");
        assert!((late.duration_ms - 250.0).abs() < 20.0, "{late:?}");
        assert!(import_part(&folder, &source, 9.0, None).is_err());

        // Cut to what plays of it.
        let part = SoundClip {
            start_ms: 200.0,
            end_ms: Some(300.0),
            ..clip
        };
        let (file, length) = cut_sound(&folder, &part).unwrap();
        assert!((length - 100.0).abs() < 0.1, "{length}");
        let peaks = wave_peaks(&folder.join(file), 2);
        assert!(
            peaks[0] < 0.01 && (peaks[1] - 0.5).abs() < 0.01,
            "{peaks:?}"
        );
        fs::remove_dir_all(folder).unwrap();
    }
}
