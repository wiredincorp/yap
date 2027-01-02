//! Updates from GitHub Releases, by the rules of the installer's own app: an
//! installed copy downloads a newer installer in the background, checks it
//! against the SHA-256 GitHub publishes, and installs it when asked to restart.
//! Any other copy only says that there is one.

use std::cmp::Ordering;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const REPOSITORY: &str = "https://github.com/wiredincorp/yap";
pub const ISSUES: &str = "https://github.com/wiredincorp/yap/issues";
pub const RELEASES: &str = "https://github.com/wiredincorp/yap/releases";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What people are shown. [`VERSION`] stays plain numbers, because the updater
/// takes a suffix for a pre-release and would not offer it to everyone.
pub const SHOWN_VERSION: &str = "1.10a";
pub const SHOWN_NAME: &str = "yap 1.10a";
const FEED: &str = "https://api.github.com/repos/wiredincorp/yap/releases?per_page=30";
const DOWNLOADS: &str = "https://github.com/wiredincorp/yap/releases/download/";
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FIRST_CHECK: Duration = Duration::from_secs(10);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

/// A semantic version such as 1.5.0 or 1.5.0-a, ordered as SemVer orders them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split_once('+').map_or(text, |(version, _)| version);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, pre.split('.').map(str::to_owned).collect()),
            None => (text, Vec::new()),
        };
        let numbers: Vec<u64> = core
            .split('.')
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        let valid = |part: &String| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        };
        pre.iter().all(valid).then_some(())?;
        Some(Self {
            core: numbers.try_into().ok()?,
            pre,
        })
    }

    pub fn is_pre_release(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.core;
        write!(f, "{major}.{minor}.{patch}")?;
        if self.is_pre_release() {
            write!(f, "-{}", self.pre.join("."))
        } else {
            Ok(())
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        // A release outranks its pre-releases.
        let core = self
            .core
            .cmp(&other.core)
            .then(other.is_pre_release().cmp(&self.is_pre_release()));
        let parts = self.pre.iter().zip(&other.pre).map(|(a, b)| {
            match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                _ => a.cmp(b),
            }
        });
        parts
            .fold(core, Ordering::then)
            .then(self.pre.len().cmp(&other.pre.len()))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    asset: String,
    url: String,
    sha256: String,
    size: u64,
}

/// The newest release above `current` with an installer that can be checked.
fn pick(releases: &Value, current: &Version, pre_releases: bool) -> Option<Release> {
    pick_where(releases, |version, pre| {
        version > current && (pre_releases || !pre)
    })
}

/// The same, or `current` itself again. That one is offered on either channel,
/// since it is what runs now.
fn pick_again(releases: &Value, current: &Version, pre_releases: bool) -> Option<Release> {
    pick_where(releases, |version, pre| {
        version == current || (version > current && (pre_releases || !pre))
    })
}

/// The newest release that is wanted, asked with its version and whether it is
/// a pre-release.
fn pick_where(releases: &Value, wanted: impl Fn(&Version, bool) -> bool) -> Option<Release> {
    let flag = |release: &Value, name: &str| release[name].as_bool() == Some(true);
    releases
        .as_array()?
        .iter()
        .filter(|release| !flag(release, "draft"))
        .filter_map(|release| {
            let version = Version::parse(release["tag_name"].as_str()?)?;
            if !wanted(
                &version,
                version.is_pre_release() || flag(release, "prerelease"),
            ) {
                return None;
            }
            release["assets"].as_array()?.iter().find_map(|asset| {
                let (name, url) = (
                    asset["name"].as_str()?,
                    asset["browser_download_url"].as_str()?,
                );
                let digest = asset["digest"].as_str()?.strip_prefix("sha256:")?;
                let checkable = digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit());
                (checkable && is_installer(name) && url.starts_with(DOWNLOADS)).then(|| Release {
                    version: version.clone(),
                    asset: name.to_owned(),
                    url: url.to_owned(),
                    sha256: digest.to_lowercase(),
                    size: asset["size"].as_u64().unwrap_or(0),
                })
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// `yap-setup-<version>-x64.exe`, or `-x64-unsigned.exe`. Also keeps a name
/// from the feed from being a path.
fn is_installer(name: &str) -> bool {
    let name = name.to_lowercase();
    let Some(rest) = name.strip_prefix("yap-setup-") else {
        return false;
    };
    let rest = rest
        .strip_suffix("-x64.exe")
        .or_else(|| rest.strip_suffix("-x64-unsigned.exe"));
    rest.is_some_and(|v| {
        !v.is_empty()
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c))
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Idle,
    Checking,
    UpToDate,
    Downloading(Version),
    /// Downloaded and checked; only the restart is left.
    Ready(Version, PathBuf),
    /// Newer, but this copy was not installed and cannot replace itself.
    Available(Version),
    Failed(String),
}

struct State {
    stage: Stage,
    changed: bool,
    /// Checks started; an older one's answer no longer counts.
    run: u64,
    /// The file being downloaded and how large it will be.
    partial: Option<(PathBuf, u64)>,
    progress: f32,
}

pub struct Updater {
    state: Arc<Mutex<State>>,
    pub pre_releases: bool,
    pub automatic: bool,
    pub installed: bool,
    next: Instant,
}

impl Updater {
    pub fn new(channel: Option<&str>, automatic: bool) -> Self {
        let own = Version::parse(VERSION).is_some_and(|v| v.is_pre_release());
        let folder = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.to_owned()));
        Self {
            state: Arc::new(Mutex::new(State {
                stage: Stage::Idle,
                changed: false,
                run: 0,
                partial: None,
                progress: 0.0,
            })),
            // A pre-release follows pre-releases until told otherwise.
            pre_releases: match channel {
                Some("PreRelease") => true,
                Some("Stable") => false,
                _ => own,
            },
            automatic,
            // The uninstaller is beside every installed copy.
            installed: folder.is_some_and(|folder| folder.join("unins000.exe").is_file()),
            next: Instant::now() + FIRST_CHECK,
        }
    }

    pub fn stage(&self) -> Stage {
        self.state.lock().unwrap().stage.clone()
    }

    /// How much of the update is downloaded, 0 to 1.
    pub fn progress(&self) -> f32 {
        self.state.lock().unwrap().progress
    }

    /// For screenshots: looks as if `version` could be had, or is part
    /// downloaded, without a file.
    pub fn pretend(&mut self, version: Version, progress: Option<f32>) {
        let mut state = self.state.lock().unwrap();
        state.progress = progress.unwrap_or(0.0);
        state.stage = if progress.is_some() {
            Stage::Downloading(version)
        } else {
            Stage::Available(version)
        };
        drop(state);
        self.automatic = false;
    }

    /// Starts the checks that are due. Whether there is something new to show.
    pub fn poll(&mut self) -> bool {
        if self.automatic && Instant::now() >= self.next {
            self.check();
        }
        let mut state = self.state.lock().unwrap();
        if let (Stage::Downloading(_), Some((file, size))) = (&state.stage, &state.partial) {
            let done = fs::metadata(file).map_or(0, |file| file.len());
            let progress = (done as f32 / (*size).max(1) as f32).min(1.0);
            if (progress - state.progress).abs() > 0.004 {
                state.progress = progress;
                state.changed = true;
            }
        }
        std::mem::take(&mut state.changed)
    }

    pub fn set_channel(&mut self, pre_releases: bool) {
        if self.pre_releases != pre_releases {
            self.pre_releases = pre_releases;
            // What the other channel found must not install.
            self.state.lock().unwrap().stage = Stage::Idle;
            self.check();
        }
    }

    pub fn check(&mut self) {
        self.next = Instant::now() + CHECK_EVERY;
        let run = {
            let mut state = self.state.lock().unwrap();
            if matches!(
                state.stage,
                Stage::Checking | Stage::Downloading(_) | Stage::Ready(..)
            ) {
                return;
            }
            state.stage = Stage::Checking;
            state.changed = true;
            state.run += 1;
            state.run
        };
        let (state, pre_releases, installed) =
            (Arc::clone(&self.state), self.pre_releases, self.installed);
        std::thread::spawn(move || {
            let set = |stage: Stage| {
                let mut state = state.lock().unwrap();
                let current = state.run == run;
                if current {
                    state.stage = stage;
                    state.changed = true;
                }
                current
            };
            let result = find(pre_releases).and_then(|release| match release {
                None => Ok(Stage::UpToDate),
                Some(release) if !installed => Ok(Stage::Available(release.version)),
                Some(release) => {
                    if !set(Stage::Downloading(release.version.clone())) {
                        return Ok(Stage::Idle);
                    }
                    let partial = updates_folder()?.join(format!("{}.partial{run}", release.asset));
                    {
                        let mut state = state.lock().unwrap();
                        if state.run == run {
                            state.partial = Some((partial.clone(), release.size));
                            state.progress = 0.0;
                        }
                    }
                    let file = download(&release, &partial)?;
                    Ok(Stage::Ready(release.version, file))
                }
            });
            set(result.unwrap_or_else(Stage::Failed));
        });
    }
}

/// The installer of this yap, or of a newer one, for adding yap-mcp to an
/// installed copy. Checked like an update.
pub fn installer_again(pre_releases: bool) -> Result<PathBuf, String> {
    let (releases, current) = published()?;
    let release = pick_again(&releases, &current, pre_releases)
        .ok_or("This version of yap has no setup to download.")?;
    let partial = updates_folder()?.join(format!("{}.partial-again", release.asset));
    download(&release, &partial)
}

/// Runs a downloaded installer, which waits for yap to close and opens it again.
/// With `helper` it also installs yap-mcp, and remembers that for updates.
pub fn run_installer(installer: &Path, helper: bool) -> Result<(), String> {
    let mut command = Command::new(installer);
    command.args([
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/NOCANCEL",
        "/CLOSEAPPLICATIONS",
        "/FORCECLOSEAPPLICATIONS",
        "/RELAUNCH=1",
    ]);
    if helper {
        command.arg("/MERGETASKS=mcp");
    }
    command
        .spawn()
        .map(drop)
        .map_err(|error| format!("The update did not start: {error}"))
}

/// Windows' own curl: HTTPS with the system's certificates and proxy.
pub fn curl(arguments: &[&str]) -> Result<Vec<u8>, String> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let output = Command::new(Path::new(&root).join("System32").join("curl.exe"))
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--connect-timeout",
            "20",
        ])
        // Servers want a name; this one says nothing about the user.
        .args(["--user-agent", &format!("yap-updater/{VERSION}")])
        .args(arguments)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn find(pre_releases: bool) -> Result<Option<Release>, String> {
    let (releases, current) = published()?;
    Ok(pick(&releases, &current, pre_releases))
}

/// What GitHub has, and the version that runs.
fn published() -> Result<(Value, Version), String> {
    let current = Version::parse(VERSION).ok_or("This build has no version.")?;
    let body = curl(&[
        "--max-time",
        "60",
        "--header",
        "Accept: application/vnd.github+json",
        FEED,
    ])?;
    let releases: Value = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    if !releases.is_array() {
        return Err("GitHub gave an unexpected answer.".into());
    }
    Ok((releases, current))
}

pub fn hash(path: &Path) -> Result<String, String> {
    hash_file(&mut fs::File::open(path).map_err(|error| error.to_string())?)
}

pub fn hash_file(file: &mut fs::File) -> Result<String, String> {
    let (mut hasher, mut buffer) = (Sha256::new(), vec![0; 1 << 16]);
    loop {
        match file.read(&mut buffer).map_err(|error| error.to_string())? {
            0 => break,
            read => hasher.update(&buffer[..read]),
        }
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn updates_folder() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("There is no folder for updates.")?;
    Ok(PathBuf::from(local).join("MicChain").join("updates"))
}

/// Keeps the installer only when it is the file GitHub says it is.
fn download(release: &Release, partial: &Path) -> Result<PathBuf, String> {
    let folder = updates_folder()?;
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let target = folder.join(&release.asset);
    // Earlier versions' installers are of no more use.
    for old in fs::read_dir(&folder)
        .map_err(|error| error.to_string())?
        .flatten()
    {
        let name = old.file_name().to_string_lossy().into_owned();
        if name != release.asset && is_installer(name.split(".partial").next().unwrap_or_default())
        {
            let _ = fs::remove_file(old.path());
        }
    }
    if target.is_file() && hash(&target)? == release.sha256 {
        return Ok(target);
    }
    curl(&[
        "--max-time",
        "900",
        "--output",
        &partial.to_string_lossy(),
        &release.url,
    ])?;
    if hash(partial)? != release.sha256 {
        let _ = fs::remove_file(partial);
        return Err("The downloaded installer did not match its published checksum.".into());
    }
    fs::rename(partial, &target).map_err(|error| error.to_string())?;
    Ok(target)
}

/// A line of the notes for this version: its heading, or a change with its
/// name and the rest of its text.
#[derive(Debug, PartialEq)]
pub enum Note {
    Heading(String),
    /// Its name, what it says, and the pages it links to.
    Change(String, String, Vec<(String, String)>),
}

/// Takes the links out of a line of Markdown, leaving what they say.
fn without_links(line: &str) -> (String, Vec<(String, String)>) {
    let (mut text, mut links, mut rest) = (String::new(), Vec::new(), line);
    while let Some((before, after)) = rest.split_once('[') {
        text += before;
        let link = after
            .split_once("](")
            .and_then(|(says, after)| {
                after
                    .split_once(')')
                    .map(|(page, after)| (says, page, after))
            })
            .filter(|(says, ..)| !says.contains('['));
        if let Some((says, page, after)) = link {
            text += says;
            if page.starts_with("https://") {
                links.push((says.to_owned(), page.to_owned()));
            }
            rest = after;
        } else {
            text.push('[');
            rest = after;
        }
    }
    (text + rest, links)
}

/// The newest version with notes in the changelog, and what they say.
pub fn whats_new(changelog: &str) -> (String, Vec<Note>) {
    let clean = |text: &str| text.replace("**", "").replace('`', "").trim().to_owned();
    for part in changelog.replace("\r\n", "\n").split("\n## ").skip(1) {
        let (version, body) = part.split_once('\n').unwrap_or((part, ""));
        let mut notes = Vec::new();
        let mut change: Option<String> = None;
        let finish = |change: &mut Option<String>, notes: &mut Vec<Note>| {
            if let Some(text) = change.take() {
                let (text, links) = without_links(&text);
                let (name, rest) = match text.strip_prefix("**").and_then(|t| t.split_once("**")) {
                    Some((name, rest)) => (clean(name), rest.trim_start_matches([':', '.', ' '])),
                    None => (String::new(), text.as_str()),
                };
                let mut rest = clean(rest).chars().collect::<Vec<_>>();
                // It followed a colon there; here it is a line of its own.
                if let Some(first) = rest.first_mut() {
                    first.make_ascii_uppercase();
                }
                notes.push(Note::Change(
                    name.trim_end_matches(['.', ':']).to_owned(),
                    rest.into_iter().collect(),
                    links,
                ));
            }
        };
        for line in body.lines() {
            if let Some(heading) = line.strip_prefix("### ") {
                finish(&mut change, &mut notes);
                notes.push(Note::Heading(clean(heading)));
            } else if let Some(text) = line.strip_prefix("- ") {
                finish(&mut change, &mut notes);
                change = Some(text.trim().to_owned());
            } else if line.trim().is_empty() {
                finish(&mut change, &mut notes);
            } else if let Some(text) = &mut change {
                text.push(' ');
                text.push_str(line.trim().trim_start_matches("- "));
            }
        }
        finish(&mut change, &mut notes);
        if notes.iter().any(|note| matches!(note, Note::Change(..))) {
            return (version.trim().to_owned(), notes);
        }
    }
    (SHOWN_VERSION.to_owned(), Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn release(tag: &str, pre: bool) -> Value {
        let name = format!("yap-setup-{}-x64-unsigned.exe", &tag[1..]);
        json!({ "tag_name": tag, "prerelease": pre, "draft": false, "assets": [
            { "name": "SHA256SUMS.txt", "browser_download_url": format!("{DOWNLOADS}{tag}/SHA256SUMS.txt"), "digest": format!("sha256:{}", "b".repeat(64)) },
            { "name": name, "browser_download_url": format!("{DOWNLOADS}{tag}/{name}"), "digest": format!("sha256:{}", "A".repeat(64)) },
        ]})
    }

    #[test]
    fn versions_are_in_order() {
        let order = [
            "1.0.0-alpha.2",
            "1.0.0-alpha.10",
            "1.0.0-alpha.x",
            "1.0.0",
            "1.4.0-a",
            "1.5.0-a",
            "1.5.0-a.1",
            "1.5.0",
            "1.10.0",
        ];
        assert!(
            order
                .windows(2)
                .all(|pair| version(pair[0]) < version(pair[1]))
        );
        assert_eq!(version("v1.5.0-a+build").to_string(), "1.5.0-a");
        assert!(
            ["1.5", "x.1.2", "1.2.3-", "1.2.3-a/b", ""]
                .iter()
                .all(|text| Version::parse(text).is_none())
        );
    }

    #[test]
    fn picks_the_newest_on_its_channel() {
        let feed = json!([
            release("v1.6.0-a", true),
            release("v1.5.1", false),
            release("v1.7.0-a", true),
            release("v1.0.0", false)
        ]);
        let current = version("1.5.0-a");
        assert_eq!(
            pick(&feed, &current, true).unwrap().version,
            version("1.7.0-a")
        );
        let stable = pick(&feed, &current, false).unwrap();
        assert_eq!(
            (stable.version, stable.sha256),
            (version("1.5.1"), "a".repeat(64))
        );
        assert_eq!(pick(&feed, &version("1.7.0"), true), None);
    }

    #[test]
    fn a_pre_release_behind_the_stable_one_is_left_for_it() {
        // Published last, but older: nobody is taken back to it.
        let mut feed = json!([
            release("v1.10.0-a", true),
            release("v1.9.2-a", true),
            release("v1.10.0", false),
            release("v1.9.0-a", true)
        ]);
        let offered = |feed: &Value, current: &str, pre_releases: bool| {
            pick(feed, &version(current), pre_releases).map(|found| found.version.to_string())
        };
        for behind in ["1.6.0-a", "1.9.0-a", "1.9.1", "1.9.2-a", "1.10.0-a"] {
            for pre_releases in [true, false] {
                assert_eq!(
                    offered(&feed, behind, pre_releases).as_deref(),
                    Some("1.10.0"),
                    "{behind}"
                );
            }
        }
        for pre_releases in [true, false] {
            assert_eq!(offered(&feed, "1.10.0", pre_releases), None);
        }
        // One that is ahead goes only to those who want them.
        feed.as_array_mut()
            .unwrap()
            .push(release("v1.11.0-a", true));
        assert_eq!(offered(&feed, "1.10.0", true).as_deref(), Some("1.11.0-a"));
        assert_eq!(offered(&feed, "1.10.0", false), None);
    }

    #[test]
    fn adding_the_helper_gets_this_version_or_a_newer_one() {
        let mut feed = json!([release("v1.11.0-a", true), release("v1.10.0", false)]);
        let found = |feed: &Value, current: &str, pre_releases: bool| {
            pick_again(feed, &version(current), pre_releases).map(|r| r.version.to_string())
        };
        assert_eq!(found(&feed, "1.10.0", false).as_deref(), Some("1.10.0"));
        assert_eq!(found(&feed, "1.10.0", true).as_deref(), Some("1.11.0-a"));
        // Never an older one, and a pre-release that runs now is still itself.
        assert_eq!(found(&feed, "1.11.0-a", false).as_deref(), Some("1.11.0-a"));
        assert_eq!(found(&feed, "1.12.0", true), None);
        feed[1]["assets"][1]["digest"] = json!(null);
        assert_eq!(found(&feed, "1.10.0", false), None);
    }

    #[test]
    fn refuses_what_it_cannot_check() {
        let current = version("1.0.0");
        for (key, value) in [
            ("digest", json!(null)),
            ("digest", json!("sha256:12")),
            (
                "browser_download_url",
                json!("https://example.com/yap-setup-2.0.0-x64.exe"),
            ),
            ("name", json!("yap-setup-..\\..\\evil-x64.exe")),
            ("name", json!("other.exe")),
        ] {
            let mut bad = release("v2.0.0", false);
            bad["assets"][1][key] = value;
            assert_eq!(pick(&json!([bad]), &current, true), None, "{key}");
        }
    }

    #[test]
    fn hashes_a_file() {
        let path = std::env::temp_dir().join(format!("yap-hash-{}", std::process::id()));
        fs::write(&path, "abc").unwrap();
        let hash = hash(&path);
        fs::remove_file(&path).unwrap();
        assert_eq!(
            hash.unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn reads_the_newest_notes() {
        let (name, notes) = whats_new(
            "# Changelog\r\n\r\n## Unreleased\r\n\r\n## 1.5.0-a\r\n\r\nIntro.\r\n\r\n### Mixer\r\n\r\n- **Pads**: a `png`\r\n  works.\r\n- Plain\r\n\r\n## 1.4.0\r\n- Old\r\n",
        );
        assert_eq!(name, "1.5.0-a");
        assert_eq!(
            notes,
            [
                Note::Heading("Mixer".into()),
                Note::Change("Pads".into(), "A png works.".into(), Vec::new()),
                Note::Change(String::new(), "Plain".into(), Vec::new()),
            ]
        );
        assert!(!whats_new(crate::settings::CHANGELOG).1.is_empty());
    }

    #[test]
    fn the_shown_version_is_this_one() {
        // Both change together, and the installer takes its name from the changelog.
        assert_eq!((VERSION, SHOWN_VERSION), ("1.10.0", "1.10a"));
        assert_eq!(SHOWN_NAME, format!("yap {SHOWN_VERSION}"));
        // What is written down for the next version stands above it.
        let changelog = crate::settings::CHANGELOG.replace("\r\n", "\n");
        let mut versions = changelog.lines().filter_map(|l| l.strip_prefix("## "));
        let newest = versions.find(|version| *version != "Unreleased");
        assert_eq!(newest, Some(SHOWN_VERSION));
    }

    #[test]
    fn links_in_the_notes_can_be_opened() {
        let (says, links) = without_links("Uses [a tool](https://a.b/c), [1] and [this](x.md).");
        assert_eq!(says, "Uses a tool, [1] and this.");
        assert_eq!(links, [("a tool".to_owned(), "https://a.b/c".to_owned())]);
    }
}
