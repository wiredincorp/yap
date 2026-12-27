//! What yap-mcp keeps, all of it in one folder on this PC: copies of the
//! recordings the user gave it, analyses they sent, and what was changed.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use yap_voice::{Clip, synth};

use crate::{canonical, new_id, short_hash, unix_seconds};

/// Enough for ten minutes of 24-bit stereo at 48 kHz, nearly twice.
pub const MOST_BYTES: u64 = 300 * 1024 * 1024;
pub const MOST_SECONDS: f64 = 600.0;
/// Recordings go after a day, analyses after a month.
const KEEP_RECORDINGS: Duration = Duration::from_secs(24 * 3600);
const KEEP_JOBS: Duration = Duration::from_secs(30 * 24 * 3600);
const MOST_JOBS: usize = 100;
/// Agents whose reading of one analysis is remembered.
const MOST_READERS: usize = 50;
/// A made-up voice, always there, to try things on.
pub const DEMO: &str = "demo";

#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    pub id: String,
    /// The file's name, without its folder.
    pub name: String,
    pub added: u64,
    pub seconds: f64,
    pub sample_rate: u32,
}

/// Only what this makes itself, so an ID can never lead to another file.
fn valid_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|rest| rest.len() == 12 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn older_than(path: &Path, age: Duration) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|elapsed| elapsed > age))
}

impl Store {
    pub fn open(root: PathBuf) -> std::io::Result<Self> {
        for folder in ["recordings", "jobs"] {
            fs::create_dir_all(root.join(folder))?;
        }
        let store = Self { root };
        store.tidy();
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn policy_file(&self) -> PathBuf {
        self.root.join("mcp.json")
    }

    fn tidy(&self) {
        for (folder, age) in [("recordings", KEEP_RECORDINGS), ("jobs", KEEP_JOBS)] {
            for entry in fs::read_dir(self.root.join(folder))
                .into_iter()
                .flatten()
                .flatten()
            {
                if older_than(&entry.path(), age) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    /// Copies a recording in. Only the user's own hand leads here: the file
    /// dialog, or the command line.
    pub fn add_recording(&self, path: &Path) -> Result<Recording, String> {
        let size = fs::metadata(path)
            .map_err(|e| format!("the file can't be opened: {e}"))?
            .len();
        if size > MOST_BYTES {
            return Err("the file is too large; ten minutes are the most".into());
        }
        let bytes = fs::read(path).map_err(|e| format!("the file can't be read: {e}"))?;
        let clip = read(&bytes)?;
        let recording = Recording {
            id: new_id("rec"),
            name: path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            added: unix_seconds(),
            seconds: (clip.seconds() * 10.0).round() / 10.0,
            sample_rate: clip.rate,
        };
        let folder = self.root.join("recordings");
        let save = || {
            fs::write(folder.join(format!("{}.wav", recording.id)), &bytes)?;
            fs::write(
                folder.join(format!("{}.json", recording.id)),
                json!(recording).to_string(),
            )
        };
        save().map_err(|e| format!("the copy can't be saved: {e}"))?;
        Ok(recording)
    }

    pub fn recordings(&self) -> Vec<Recording> {
        let mut list: Vec<Recording> = fs::read_dir(self.root.join("recordings"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| serde_json::from_slice(&fs::read(e.path()).ok()?).ok())
            .filter(|r: &Recording| valid_id(&r.id, "rec"))
            .collect();
        list.sort_by_key(|r| std::cmp::Reverse(r.added));
        list
    }

    pub fn clip(&self, id: &str) -> Result<Clip, String> {
        if id == DEMO {
            return Ok(synth::voice(48_000, 12.0, &synth::Voice::default()));
        }
        if !valid_id(id, "rec") {
            return Err(
                "a recording is named by its ID from list_recordings, never by a path".into(),
            );
        }
        let bytes = fs::read(self.root.join("recordings").join(format!("{id}.wav")))
            .map_err(|_| "there is no such recording; they are kept for a day".to_owned())?;
        read(&bytes)
    }

    pub fn forget_recording(&self, id: &str) -> Result<(), String> {
        if !valid_id(id, "rec") {
            return Err("there is no such recording".into());
        }
        let folder = self.root.join("recordings");
        let _ = fs::remove_file(folder.join(format!("{id}.json")));
        fs::remove_file(folder.join(format!("{id}.wav")))
            .map_err(|_| "there is no such recording".into())
    }

    /// Saves an analysis the user sent. Its ID is made from what is in it,
    /// and it is never written again.
    pub fn add_job(&self, mut job: Value) -> Result<Value, String> {
        job["createdAt"] = json!(unix_seconds());
        job["salt"] = json!(new_id("s"));
        let id = format!("job-{}", short_hash(canonical(&job).as_bytes(), 12));
        job["id"] = json!(id);
        // Written aside first, so whoever watches never sees half of one.
        let folder = self.root.join("jobs");
        let (aside, path) = (
            folder.join(format!("{id}.tmp")),
            folder.join(format!("{id}.json")),
        );
        fs::write(&aside, job.to_string())
            .and_then(|()| fs::rename(&aside, &path))
            .map_err(|e| format!("the analysis can't be saved: {e}"))?;
        for old in self.jobs().into_iter().skip(MOST_JOBS) {
            let id = old["id"].as_str().unwrap_or("-");
            for file in ["json", "read"] {
                let _ = fs::remove_file(folder.join(format!("{id}.{file}")));
            }
        }
        Ok(job)
    }

    fn readers(&self, id: &str) -> Vec<String> {
        if !valid_id(id, "job") {
            return Vec::new();
        }
        fs::read(self.root.join("jobs").join(format!("{id}.read")))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Whether this agent read that analysis before.
    pub fn was_read(&self, id: &str, reader: &str) -> bool {
        self.readers(id).contains(&cut(reader))
    }

    /// Notes that it did. Only a hint for the agent, so failing is fine.
    pub fn mark_read(&self, id: &str, reader: &str) {
        let (mut readers, reader) = (self.readers(id), cut(reader));
        if valid_id(id, "job") && !readers.contains(&reader) && readers.len() < MOST_READERS {
            readers.push(reader);
            let path = self.root.join("jobs").join(format!("{id}.read"));
            let _ = fs::write(path, json!(readers).to_string());
        }
    }

    pub fn job_ids(&self) -> Vec<String> {
        fs::read_dir(self.root.join("jobs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| Some(e.path().file_stem()?.to_str()?.to_owned()))
            .collect()
    }

    /// The newest first.
    pub fn jobs(&self) -> Vec<Value> {
        let mut list: Vec<Value> = self
            .job_ids()
            .iter()
            .filter_map(|id| self.job(id).ok())
            .collect();
        list.sort_by_key(|job| std::cmp::Reverse(job["createdAt"].as_u64()));
        list
    }

    pub fn job(&self, id: &str) -> Result<Value, String> {
        let gone = || "there is no such analysis; they are kept for a month".to_owned();
        if !valid_id(id, "job") {
            return Err(gone());
        }
        let bytes =
            fs::read(self.root.join("jobs").join(format!("{id}.json"))).map_err(|_| gone())?;
        let mut job: Value = serde_json::from_slice(&bytes).map_err(|_| gone())?;
        // Changed behind our back, it is not what the user sent.
        let mut body = job.clone();
        if let Some(body) = body.as_object_mut() {
            body.remove("id");
        }
        if format!("job-{}", short_hash(canonical(&body).as_bytes(), 12)) != id {
            return Err("this analysis was changed after it was sent".into());
        }
        if let Some(job) = job.as_object_mut() {
            job.remove("salt");
        }
        Ok(job)
    }

    /// Adds a line to the history. Values only, never audio or plugin state.
    pub fn remember(&self, entry: Value) {
        let path = self.root.join("history.jsonl");
        // A long one starts over, and keeps the one before.
        if fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
            let _ = fs::rename(&path, self.root.join("history.1.jsonl"));
        }
        let mut entry = entry;
        entry["at"] = json!(unix_seconds());
        let written = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| writeln!(file, "{entry}"));
        if let Err(error) = written {
            eprintln!("yap-mcp: the history can't be written: {error}");
        }
    }

    pub fn history(&self, most: usize) -> Vec<Value> {
        let text = fs::read_to_string(self.root.join("history.jsonl")).unwrap_or_default();
        text.lines()
            .rev()
            .take(most)
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}

/// A name an agent gave itself may be anything.
fn cut(reader: &str) -> String {
    reader.chars().take(80).collect()
}

fn read(bytes: &[u8]) -> Result<Clip, String> {
    let (rate, stereo) = micchain_engine::sounds::read_wav(bytes)?;
    let clip = Clip { rate, stereo };
    if !(16_000..=192_000).contains(&rate) {
        return Err("the recording must be between 16 and 192 kHz".into());
    }
    if clip.seconds() > MOST_SECONDS {
        return Err("the recording is too long; ten minutes are the most".into());
    }
    if clip.stereo.iter().any(|x| !x.is_finite()) {
        return Err("the file has values in it that are not sound".into());
    }
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_never_leads_out_of_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path().join("mcp")).unwrap();
        fs::write(folder.path().join("secret.wav"), b"x").unwrap();
        for id in [
            "../../secret",
            "C:\\Windows\\x",
            "rec-../../secret",
            "rec-",
            "",
            "rec-00000000000g",
        ] {
            assert!(store.clip(id).is_err(), "{id}");
            assert!(store.job(id).is_err(), "{id}");
            assert!(store.forget_recording(id).is_err(), "{id}");
        }
        assert!(folder.path().join("secret.wav").exists());
    }

    #[test]
    fn a_recording_is_copied_and_the_original_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path().join("mcp")).unwrap();
        let original = folder.path().join("take 1.wav");
        let wav = yap_voice::render::wav(&store.clip(DEMO).unwrap());
        fs::write(&original, &wav).unwrap();
        let recording = store.add_recording(&original).unwrap();
        assert_eq!(recording.name, "take 1.wav");
        assert_eq!(store.recordings().len(), 1);
        assert_eq!(store.clip(&recording.id).unwrap().rate, 48_000);
        store.forget_recording(&recording.id).unwrap();
        assert!(store.recordings().is_empty());
        assert_eq!(fs::read(&original).unwrap(), wav);
        fs::write(&original, b"RIFF nonsense").unwrap();
        assert!(store.add_recording(&original).is_err());
    }

    #[test]
    fn each_agent_reads_an_analysis_for_itself() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path().to_owned()).unwrap();
        let job = store.add_job(json!({ "goal": "clearSpeech" })).unwrap();
        let id = job["id"].as_str().unwrap();
        assert!(!store.was_read(id, "codex"));
        store.mark_read(id, "codex");
        store.mark_read(id, "codex");
        assert!(store.was_read(id, "codex") && !store.was_read(id, "Claude on the web"));
        assert_eq!(store.readers(id).len(), 1);
        for n in 0..100 {
            store.mark_read(id, &format!("{n}{}", "x".repeat(5_000)));
        }
        assert_eq!(store.readers(id).len(), MOST_READERS);
        assert_eq!(store.jobs().len(), 1, "the notes are not analyses");
        store.mark_read("../mcp", "codex");
        assert!(!folder.path().join("mcp.read").exists());
    }

    #[test]
    fn a_job_that_was_changed_is_not_believed() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path().to_owned()).unwrap();
        let job = store.add_job(json!({ "goal": "clearSpeech" })).unwrap();
        let id = job["id"].as_str().unwrap();
        assert_eq!(store.job(id).unwrap()["goal"], "clearSpeech");
        let path = folder.path().join("jobs").join(format!("{id}.json"));
        let text = fs::read_to_string(&path)
            .unwrap()
            .replace("clearSpeech", "polishedRap");
        fs::write(&path, text).unwrap();
        assert!(store.job(id).unwrap_err().contains("changed"));
        assert!(store.jobs().is_empty());
    }
}
