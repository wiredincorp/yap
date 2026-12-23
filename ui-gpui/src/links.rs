//! Sounds from links: yt-dlp, a program by other people that yap runs when it
//! is there, gets the sound and the picture of a page. yap fetches it only
//! when asked to, from its own page on GitHub, or uses the one that is already
//! on this PC.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::pictures::{is_picture, keep_picture};
use crate::store::{SoundClip, import_part, new_id};
use crate::update::{curl, hash};

/// Where yt-dlp comes from.
pub const HOME: &str = "https://github.com/yt-dlp/yt-dlp";
const LATEST: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
const DOWNLOADS: &str = "https://github.com/yt-dlp/yt-dlp/releases/download/";
const PROGRAM: &str = "yt-dlp.exe";

/// yt-dlp on this PC.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    path: PathBuf,
    /// The version yap installed; none when it was here already.
    pub installed: Option<String>,
}

fn tools_folder() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join("MicChain").join("tools"))
}

/// The one yap installed, else one that programs find by its name.
pub fn find_tool() -> Option<Tool> {
    if let Some(folder) = tools_folder() {
        let path = folder.join(PROGRAM);
        let version = fs::read_to_string(folder.join("yt-dlp.txt"));
        if let (true, Ok(version)) = (path.is_file(), version) {
            return Some(Tool {
                path,
                installed: Some(version.trim().to_owned()),
            });
        }
    }
    let folders = std::env::var_os("PATH")?;
    std::env::split_paths(&folders)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(PROGRAM))
        .find(|path| path.is_file())
        .map(|path| Tool {
            path,
            installed: None,
        })
}

/// The version, address and SHA-256 of the newest yt-dlp in GitHub's answer.
fn newest(release: &Value) -> Result<(String, String, String), String> {
    let missing = || "GitHub has no yt-dlp for Windows now.".to_owned();
    let version = release["tag_name"].as_str().ok_or_else(missing)?;
    let assets = release["assets"].as_array().ok_or_else(missing)?;
    let asset = assets.iter().find(|asset| asset["name"] == PROGRAM);
    let asset = asset.ok_or_else(missing)?;
    let link = asset["browser_download_url"].as_str().unwrap_or_default();
    let digest = asset["digest"].as_str().unwrap_or_default();
    let digest = digest.strip_prefix("sha256:").unwrap_or_default();
    let hex = digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit());
    // Never run what cannot be checked.
    if !link.starts_with(DOWNLOADS) || !hex {
        return Err("GitHub says too little about yt-dlp to check it.".into());
    }
    Ok((version.into(), link.into(), digest.to_lowercase()))
}

/// Gets the newest yt-dlp, or a newer one. Slow: run it off the UI thread.
pub fn install() -> Result<Tool, String> {
    let folder = tools_folder().ok_or("There is no folder for it.")?;
    let body = curl(&[
        "--max-time",
        "60",
        "--header",
        "Accept: application/vnd.github+json",
        LATEST,
    ])?;
    let release: Value = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    let (version, link, digest) = newest(&release)?;
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let partial = folder.join("yt-dlp.partial");
    let shown = partial.to_string_lossy().into_owned();
    let fetched = curl(&[
        "--max-time",
        "900",
        "--max-filesize",
        "150000000",
        "--output",
        &shown,
        &link,
    ])
    .and_then(|_| hash(&partial))
    .and_then(|found| {
        if found == digest {
            Ok(())
        } else {
            Err("The download is not the file GitHub has. Nothing was installed.".into())
        }
    })
    .and_then(|()| {
        let path = folder.join(PROGRAM);
        fs::rename(&partial, &path)
            .and_then(|()| fs::write(folder.join("yt-dlp.txt"), &version))
            .map_err(|error| format!("Couldn't save yt-dlp: {error}"))?;
        Ok(Tool {
            path,
            installed: Some(version),
        })
    });
    if fetched.is_err() {
        let _ = fs::remove_file(&partial);
    }
    fetched
}

/// Removes the yt-dlp that yap installed.
pub fn uninstall() -> Result<(), String> {
    let folder = tools_folder().ok_or("There is no folder for it.")?;
    let _ = fs::remove_file(folder.join("yt-dlp.txt"));
    fs::remove_file(folder.join(PROGRAM)).map_err(|error| error.to_string())
}

/// The address in `text`, when it is one of a web page.
pub fn read_link(text: &str) -> Option<String> {
    let text = text.trim();
    let lower = text.to_lowercase();
    let link = if lower.starts_with("https://") || lower.starts_with("http://") {
        text.to_owned()
    } else if lower.contains("://") {
        return None;
    } else {
        format!("https://{text}")
    };
    let host = link.split("://").nth(1)?.split(['/', '?', '#']).next()?;
    let named = host.contains('.') && !host.starts_with(['.', '-']) && !host.ends_with('.');
    let plain = !link.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"');
    (named && plain).then_some(link)
}

/// Reads a time: "83", "1:23", "1:02:03", "1m23s", "83s".
pub fn read_time(text: &str) -> Option<f64> {
    let text = text.trim().to_lowercase().replace(',', ".");
    let number = |part: &str| part.parse::<f64>().ok().filter(|n| *n >= 0.0);
    if text.is_empty() {
        return None;
    }
    if text.contains(':') {
        let parts = text.split(':').map(number).collect::<Option<Vec<_>>>()?;
        let seconds = parts.iter().fold(0.0, |all, part| all * 60.0 + part);
        return (parts.len() <= 3).then_some(seconds);
    }
    if let Some(ms) = text.strip_suffix("ms") {
        return Some(number(ms.trim())? / 1000.0);
    }
    let (mut seconds, mut rest) = (0.0, text.as_str());
    for (unit, worth) in [('h', 3600.0), ('m', 60.0), ('s', 1.0)] {
        if let Some((value, after)) = rest.split_once(unit) {
            seconds += number(value.trim())? * worth;
            rest = after.trim();
        }
    }
    if !rest.is_empty() {
        seconds += number(rest)?;
    }
    Some(seconds)
}

/// The moment a link points to, as in "…&t=83".
pub fn start_in(link: &str) -> Option<f64> {
    let after = link.split_once(['?', '#'])?.1;
    after
        .split(['&', '?', '#'])
        .filter_map(|part| part.split_once('='))
        .find(|(name, _)| matches!(*name, "t" | "start" | "time_continue"))
        .and_then(|(_, time)| read_time(time))
        .filter(|seconds| *seconds > 0.0)
}

/// How far a sound from a link is.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub title: Option<String>,
    /// How much of it is here, 0 to 1. All of it while Windows reads it.
    pub share: f32,
}

/// Every program a download runs, so that all of them end with it.
struct Job(HANDLE);

// SAFETY: a job's handle can be used from any thread.
unsafe impl Send for Job {}

impl Job {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: plain calls on a handle owned by the new value.
        unsafe {
            let job = Self(CreateJobObjectW(None, None)?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )?;
            Ok(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: closed only here.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// A download, seen from the window.
#[derive(Clone, Default)]
pub struct Fetching {
    progress: Arc<Mutex<Progress>>,
    /// The programs that run, or `None` once it was cancelled.
    job: Arc<Mutex<Stage>>,
}

#[derive(Default)]
enum Stage {
    #[default]
    Waiting,
    Running(Job),
    Cancelled,
}

impl Fetching {
    pub fn progress(&self) -> Progress {
        self.progress
            .lock()
            .map_or_else(|p| p.into_inner().clone(), |p| p.clone())
    }

    pub fn cancel(&self) {
        let Ok(mut stage) = self.job.lock() else {
            return;
        };
        if let Stage::Running(job) = &*stage {
            // SAFETY: the handle is open while the stage holds it.
            unsafe {
                let _ = TerminateJobObject(job.0, 1);
            }
        }
        *stage = Stage::Cancelled;
    }

    fn is_cancelled(&self) -> bool {
        self.job
            .lock()
            .is_ok_and(|stage| matches!(*stage, Stage::Cancelled))
    }

    fn note(&self, line: &str) {
        let Ok(mut progress) = self.progress.lock() else {
            return;
        };
        if let Some(title) = line.strip_prefix("yap-title ") {
            progress.title = Some(title.trim().to_owned());
        } else if let Some(share) = line.strip_prefix("yap-at ") {
            let share = share.trim().trim_end_matches('%');
            if let Ok(percent) = share.parse::<f32>() {
                progress.share = (percent / 100.0).clamp(0.0, 1.0);
            }
        }
    }
}

/// What went wrong, out of what yt-dlp says.
fn reason(errors: &str) -> String {
    let line = errors.lines().rev().find_map(|l| l.strip_prefix("ERROR: "));
    let Some(line) = line else {
        return "yt-dlp could not get this link.".into();
    };
    // "[site] id: what happened; please report this…"
    let mut says = line;
    if let Some(rest) = line.strip_prefix('[')
        && let Some((_, after)) = rest.split_once("] ")
    {
        says = after.split_once(": ").map_or(after, |(_, what)| what);
    }
    let says = says.split("; please report").next().unwrap_or(says);
    if says.starts_with("Unsupported URL") {
        return "yt-dlp doesn't know this page.".into();
    }
    let short: String = says.chars().take(220).collect();
    format!("yt-dlp says: {}", short.trim())
}

/// A folder of its own for a download, gone with it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Gets the sound of a page into the soundboard's `folder`, with its title and
/// its picture. A long one is kept from `from` seconds on. Slow: run it off
/// the UI thread. `Ok(None)` when it was cancelled.
pub fn fetch(
    tool: &Tool,
    link: &str,
    from: f64,
    folder: &Path,
    fetching: &Fetching,
) -> Result<Option<SoundClip>, String> {
    let scratch = Scratch(std::env::temp_dir().join(format!("yap-link-{}", new_id())));
    fs::create_dir_all(&scratch.0).map_err(|error| error.to_string())?;
    let mut child = Command::new(&tool.path)
        // The user's own settings could do anything, such as keep a playlist.
        .args(["--ignore-config", "--no-playlist", "--playlist-items", "1"])
        .args(["--no-simulate", "--newline", "--progress"])
        .args(["--encoding", "utf-8", "--socket-timeout", "20"])
        .args(["--match-filters", "!is_live", "--max-filesize", "700M"])
        // What Windows reads without help, and no surround sound.
        .args([
            "--format",
            "ba[ext=m4a][audio_channels<=?2]/ba[ext=mp3]/b[ext=mp4]/ba/b",
        ])
        .arg("--write-thumbnail")
        .args(["--output", "sound.%(ext)s"])
        .args(["--print", "before_dl:yap-title %(title)s"])
        .args([
            "--progress-template",
            "download:yap-at %(progress._percent_str)s",
        ])
        .args(["--", link])
        .current_dir(&scratch.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|error| format!("yt-dlp doesn't start: {error}"))?;
    let job = Job::new().map_err(|error| error.to_string());
    let assigned = job.and_then(|job| {
        // SAFETY: the child's handle is open as long as `child` is.
        unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) }
            .map_err(|error| error.to_string())?;
        Ok(job)
    });
    let started = assigned.and_then(|job| {
        let mut stage = fetching.job.lock().map_err(|error| error.to_string())?;
        // Cancelled already: the job goes, and the program with it.
        if !matches!(*stage, Stage::Cancelled) {
            *stage = Stage::Running(job);
        }
        Ok(())
    });
    if let Err(error) = started {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let errors = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = stderr.read_to_end(&mut all);
            String::from_utf8_lossy(&all).into_owned()
        })
    });
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            fetching.note(&String::from_utf8_lossy(&line));
        }
    }
    let done = child.wait().map_err(|error| error.to_string())?;
    let errors = errors.and_then(|errors| errors.join().ok());
    if fetching.is_cancelled() {
        // Its files are free a moment after it ends.
        std::thread::sleep(Duration::from_millis(300));
        return Ok(None);
    }
    let files: Vec<PathBuf> = fs::read_dir(&scratch.0)
        .map_err(|error| error.to_string())?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    let sound = files.iter().find(|file| !is_picture(file));
    let Some(sound) = sound.filter(|_| done.success()) else {
        let errors = errors.unwrap_or_default();
        return Err(if errors.contains("ERROR: ") || !done.success() {
            reason(&errors)
        } else {
            "This is live now, or too large.".into()
        });
    };
    let title = fetching.progress().title.unwrap_or_default();
    let mut clip = import_part(folder, sound, from, Some(&title))?;
    // A sound without a picture is still one.
    if let Some(picture) = files.iter().find(|file| is_picture(file)) {
        clip.image = keep_picture(folder, picture).ok();
    }
    if fetching.is_cancelled() {
        for file in [Some(&clip.file), clip.image.as_ref()]
            .into_iter()
            .flatten()
        {
            let _ = fs::remove_file(folder.join(file));
        }
        return Ok(None);
    }
    Ok(Some(clip))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_release_that_can_be_checked_is_taken() {
        let release = |link: &str, digest: &str| {
            json!({ "tag_name": "2026.12.12", "assets": [
                { "name": "yt-dlp", "browser_download_url": "x", "digest": "sha256:0" },
                { "name": "yt-dlp.exe", "browser_download_url": link, "digest": digest },
            ]})
        };
        let good = format!("{DOWNLOADS}2026.12.12/yt-dlp.exe");
        let digest = format!("sha256:{}", "aB".repeat(32));
        let (version, link, hash) = newest(&release(&good, &digest)).unwrap();
        assert_eq!((version.as_str(), link), ("2026.12.12", good.clone()));
        assert_eq!(hash, "ab".repeat(32));
        assert!(newest(&release("https://example.com/yt-dlp.exe", &digest)).is_err());
        assert!(newest(&release(&good, "sha256:12")).is_err());
        assert!(newest(&release(&good, "")).is_err());
        assert!(newest(&json!({ "message": "rate limited" })).is_err());
    }

    #[test]
    fn links_are_only_those_of_web_pages() {
        let link = |text: &str| read_link(text);
        assert_eq!(
            link(" https://youtu.be/a?t=3 ").unwrap(),
            "https://youtu.be/a?t=3"
        );
        assert_eq!(link("youtu.be/a").unwrap(), "https://youtu.be/a");
        for bad in [
            "",
            "hello",
            "file:///C:/x",
            "ftp://a.b/c",
            "--exec x.y",
            "a b.c",
            "-o.x",
        ] {
            assert_eq!(link(bad), None, "{bad}");
        }
    }

    #[test]
    fn times_are_read_as_people_write_them() {
        for (text, seconds) in [
            ("83", 83.0),
            ("1:23", 83.0),
            ("1:02:03.5", 3723.5),
            ("1m23s", 83.0),
            ("1h2m3s", 3723.0),
            ("83s", 83.0),
            ("250ms", 0.25),
            ("0,5", 0.5),
        ] {
            assert_eq!(read_time(text), Some(seconds), "{text}");
        }
        for bad in ["", "soon", "-3", "1:2:3:4", "1:x"] {
            assert_eq!(read_time(bad), None, "{bad}");
        }
        assert_eq!(start_in("https://youtu.be/a?si=x&t=83"), Some(83.0));
        assert_eq!(start_in("https://a.b/c#t=1m3s"), Some(63.0));
        assert_eq!(start_in("https://a.b/c?t=0"), None);
        assert_eq!(start_in("https://a.b/c"), None);
    }

    #[test]
    fn says_what_went_wrong_in_short() {
        let says = reason("WARNING: old\nERROR: [youtube] abc: This video is unavailable\n");
        assert_eq!(says, "yt-dlp says: This video is unavailable");
        let says = reason("ERROR: [x] a: Broken; please report this issue on GitHub\n");
        assert_eq!(says, "yt-dlp says: Broken");
        assert_eq!(
            reason("ERROR: Unsupported URL: https://a.b"),
            "yt-dlp doesn't know this page."
        );
        assert_eq!(reason("Killed"), "yt-dlp could not get this link.");
    }

    #[test]
    fn follows_what_yt_dlp_prints() {
        let fetching = Fetching::default();
        for line in [
            "yap-title A: b — c\r",
            "yap-at  12.5%\r",
            "noise",
            "yap-at N/A",
        ] {
            fetching.note(line);
        }
        let progress = fetching.progress();
        assert_eq!(progress.title.as_deref(), Some("A: b — c"));
        assert_eq!(progress.share, 0.125);
        fetching.cancel();
        assert!(fetching.is_cancelled());
    }
}
