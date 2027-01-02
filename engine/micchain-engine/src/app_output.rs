//! Taking apps off the speakers (roadmap F8).
//!
//! App audio records an app by process loopback, which hears the app on any
//! output, so the app still plays on its own device too. With this opt-in
//! setting the engine also sends each app the user marked to a **quiet
//! output**, a device nobody listens to (a spare virtual cable, an unused
//! output), while its capture runs. Its sound then reaches the user only
//! through its channel. When the capture stops for any reason (the route is
//! turned off, audio stops, the engine exits) the app is put back where the
//! user had it: on the output chosen for it in Windows, or else on the
//! Windows default.
//!
//! Windows has no documented API for an app's output (see
//! `micchain_core::app_output`). Every change runs in a child process
//! (`yap-engine --app-output`), so an interface a Windows update changed can
//! only fail or crash that child: the feature then stops, says why, and
//! leaves everything else running. Windows keeps the choice for the app after
//! it closes, so apps yap moved are saved (`moved`) and put back the next time
//! they run, even after a crash.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub use micchain_core::app_output::{AppOutputError, Changed};
use serde::{Deserialize, Serialize};

/// The child's exit code when Windows doesn't offer the interface.
pub const EXIT_UNAVAILABLE: u8 = 3;
/// The child's exit code when no process given has sound open.
pub const EXIT_NO_SESSION: u8 = 4;
/// Longest a child may take.
const CHILD_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an app that could not be moved waits before the next try, so a
/// failing app doesn't start a child on every reconcile tick.
const RETRY_AFTER: Duration = Duration::from_secs(10);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes an app's output. The engine's is [`ChildMover`]; tests use fakes.
pub trait Mover: Send + Sync {
    /// Sends the app that owns `pids` to `device` (`None`: the Windows
    /// default), trying the processes in order.
    fn move_app(&self, pids: &[u32], device: Option<&str>) -> Result<Changed, AppOutputError>;
}

/// Runs each change in `yap-engine --app-output`.
pub struct ChildMover {
    pub engine: PathBuf,
}

impl Mover for ChildMover {
    fn move_app(&self, pids: &[u32], device: Option<&str>) -> Result<Changed, AppOutputError> {
        let mut command = Command::new(&self.engine);
        command
            .arg("--app-output")
            .arg(device.unwrap_or("default"))
            .args(pids.iter().map(u32::to_string))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            AppOutputError::Failed(format!("could not start the output change: {error}"))
        })?;
        let deadline = Instant::now() + CHILD_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(AppOutputError::Unavailable(
                        "Windows didn't answer in time".to_owned(),
                    ));
                }
                Err(error) => return Err(AppOutputError::Failed(error.to_string())),
            }
        };
        let read = |pipe: Option<&mut dyn std::io::Read>| {
            let mut text = String::new();
            if let Some(pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text.trim().to_owned()
        };
        let stdout = read(child.stdout.as_mut().map(|p| p as &mut dyn std::io::Read));
        let stderr = read(child.stderr.as_mut().map(|p| p as &mut dyn std::io::Read));
        child_result(status.code(), &stdout, &stderr)
    }
}

/// What a child's exit means. Anything but the known codes, such as a crash
/// inside a changed interface, counts as Windows no longer offering it.
fn child_result(code: Option<i32>, stdout: &str, stderr: &str) -> Result<Changed, AppOutputError> {
    let message = |fallback: &str| {
        if stderr.is_empty() {
            fallback.to_owned()
        } else {
            stderr.to_owned()
        }
    };
    match code {
        Some(0) => {
            let mut lines = stdout.lines().map(str::trim);
            let pid = lines.next().and_then(|pid| pid.parse().ok());
            let before = lines.next().filter(|id| !id.is_empty());
            pid.map(|pid| Changed {
                pid,
                before: before.map(str::to_owned),
            })
            .ok_or_else(|| AppOutputError::Failed("the output change gave no answer".to_owned()))
        }
        Some(1) => Err(AppOutputError::Failed(message(
            "Windows refused the change",
        ))),
        Some(code) if code == i32::from(EXIT_UNAVAILABLE) => Err(AppOutputError::Unavailable(
            message("Windows doesn't offer per-app output"),
        )),
        Some(code) if code == i32::from(EXIT_NO_SESSION) => Err(AppOutputError::NoSession),
        code => Err(AppOutputError::Unavailable(format!(
            "the call into Windows stopped unexpectedly ({}); a Windows update may have changed it",
            code.map_or_else(
                || "no exit code".to_owned(),
                |c| format!("exit code {c:#x}")
            )
        ))),
    }
}

/// The child side of [`ChildMover`]: `--app-output <DEVICE|default> <PID>...`.
/// Prints the process that worked, and under it the output the app was set to
/// before if it had one. Returns the exit code.
pub fn run_child(args: &[String]) -> u8 {
    let Some((device, pids)) = args.split_first() else {
        eprintln!("--app-output needs a device and process IDs");
        return 2;
    };
    let Ok(pids) = pids
        .iter()
        .map(|p| p.parse())
        .collect::<Result<Vec<u32>, _>>()
    else {
        eprintln!("--app-output needs process IDs");
        return 2;
    };
    let device = (device != "default").then_some(device.as_str());
    match micchain_core::app_output::set_app_output(&pids, device) {
        Ok(changed) => {
            println!("{}", changed.pid);
            if let Some(before) = changed.before {
                println!("{before}");
            }
            0
        }
        Err(AppOutputError::Unavailable(message)) => {
            eprintln!("{message}");
            EXIT_UNAVAILABLE
        }
        Err(AppOutputError::NoSession) => EXIT_NO_SESSION,
        Err(AppOutputError::Failed(message)) => {
            eprintln!("{message}");
            1
        }
    }
}

/// An app yap sent to a quiet output and has not put back yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedApp {
    pub exe: String,
    /// Where it went; empty when a change failed part way, so where it
    /// plays is unknown and it is put back (or moved again) to be sure.
    pub device_id: String,
    /// The output the user had chosen for the app in Windows, such as the
    /// Music channel of a GoXLR: it goes back there. `None`: to the Windows
    /// default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

impl MovedApp {
    fn off_speakers(&self) -> bool {
        !self.device_id.is_empty()
    }
}

/// Saved in `app-output.json`. A missing file is the default: off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OutputSettings {
    /// The user allowed yap to change apps' outputs.
    pub enabled: bool,
    /// The quiet output: a playback device nobody listens to.
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    /// Saved before each change, so a crash is undone at the next start.
    pub moved: Vec<MovedApp>,
}

/// What the engine knows about the devices, refreshed on each tick.
#[derive(Debug, Clone, Default)]
pub struct OutputContext {
    /// Active playback devices: ID and name.
    pub outputs: Vec<(String, String)>,
    /// Devices that must not be the quiet output, with why.
    pub blocked: Vec<(String, &'static str)>,
}

impl OutputContext {
    /// Why `id` can't be the quiet output, if it can't.
    pub fn blocked(&self, id: &str) -> Option<&'static str> {
        self.blocked
            .iter()
            .find(|(blocked, _)| blocked.eq_ignore_ascii_case(id))
            .map(|(_, why)| *why)
    }
}

/// One app, as the capture side sees it.
#[derive(Debug, Clone, Default)]
pub struct AppView {
    pub exe: String,
    /// The user marked it, and its capture runs now.
    pub wanted: bool,
    /// Its processes, those with sound open first; empty when it isn't running.
    pub pids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Move { exe: String, device: String },
    Restore { exe: String },
}

/// The device apps go to now, or why none does.
fn target(
    settings: &OutputSettings,
    context: &OutputContext,
    unavailable: bool,
    stopping: bool,
) -> Result<String, String> {
    if stopping {
        return Err("yap is stopping".to_owned());
    }
    if !settings.enabled {
        return Err("off".to_owned());
    }
    if unavailable {
        return Err("Windows doesn't offer it".to_owned());
    }
    let id = settings
        .device_id
        .as_deref()
        .ok_or("Choose an output you don't listen to.")?;
    if !context.outputs.iter().any(|(output, _)| output == id) {
        return Err(format!(
            "{} isn't connected, so apps stay on your speakers.",
            settings
                .device_name
                .as_deref()
                .unwrap_or("The quiet output")
        ));
    }
    if let Some(why) = context.blocked(id) {
        return Err(why.to_owned());
    }
    Ok(id.to_owned())
}

/// What to change: move marked apps whose capture runs to `target`, and put
/// back every moved app that is no longer marked, captured, or on `target`.
/// An app that isn't running can't be changed and waits. `waiting` apps were
/// tried a moment ago and are left alone.
fn plan(
    moved: &[MovedApp],
    target: Option<&str>,
    apps: &[AppView],
    waiting: impl Fn(&str) -> bool,
) -> Vec<Action> {
    let mut actions = Vec::new();
    for app in apps {
        if app.pids.is_empty() || waiting(&app.exe) {
            continue;
        }
        let now = moved.iter().find(|m| m.exe == app.exe);
        match (target, now) {
            (Some(device), now) if app.wanted => {
                if now.is_none_or(|m| !m.device_id.eq_ignore_ascii_case(device)) {
                    actions.push(Action::Move {
                        exe: app.exe.clone(),
                        device: device.to_owned(),
                    });
                }
            }
            (_, Some(_)) => actions.push(Action::Restore {
                exe: app.exe.clone(),
            }),
            _ => {}
        }
    }
    actions
}

/// The quiet output for the app, and how each app stands.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputState {
    pub enabled: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    /// Windows still offers the interface, as far as yap has seen.
    pub available: bool,
    /// Why apps aren't being moved while it is on: no device, a device that
    /// is missing or one that is heard. `None` while it works.
    pub problem: Option<String>,
    /// The last thing that went wrong in Windows, such as the interface
    /// having changed.
    pub error: Option<String>,
    /// Apps yap has moved and not put back.
    pub moved: Vec<String>,
}

/// A change to [`OutputSettings`]; absent fields are left alone.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct OutputPatch {
    pub enabled: Option<bool>,
    /// An empty string clears it.
    pub device_id: Option<String>,
    pub device_name: Option<String>,
}

#[derive(Default)]
struct State {
    settings: OutputSettings,
    context: OutputContext,
    unavailable: Option<String>,
    stopping: bool,
    /// The last failure for each app.
    errors: HashMap<String, String>,
    /// Apps not to try again before then.
    retry: HashMap<String, Instant>,
}

pub struct AppOutput {
    state: Mutex<State>,
    /// Held while changes run, so two reconciles never move one app twice.
    work: Mutex<()>,
    mover: Option<Box<dyn Mover>>,
    path: Option<PathBuf>,
}

impl AppOutput {
    /// Settings from `path`; `mover` is `None` where the engine can't start
    /// its own child, which leaves the feature unavailable.
    pub fn open(path: Option<PathBuf>, mover: Option<Box<dyn Mover>>) -> Self {
        let settings = path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            state: Mutex::new(State {
                settings,
                ..State::default()
            }),
            work: Mutex::new(()),
            mover,
            path,
        }
    }

    fn save(&self, settings: &OutputSettings) {
        if let Some(path) = &self.path
            && let Ok(text) = serde_json::to_vec_pretty(settings)
        {
            let temporary = path.with_extension("json.tmp");
            if std::fs::write(&temporary, text).is_ok() {
                let _ = std::fs::rename(&temporary, path);
            }
        }
    }

    /// Whether a reconcile has anything to do here: then it looks up which
    /// processes have sound open.
    pub fn active(&self) -> bool {
        let state = lock(&self.state);
        state.settings.enabled || !state.settings.moved.is_empty()
    }

    /// The devices, from the engine's tick. A quiet output that is found
    /// again by name under a new ID keeps working.
    pub fn set_context(&self, context: OutputContext) {
        let mut state = lock(&self.state);
        let settings = &mut state.settings;
        let mut renamed = false;
        if let (Some(id), Some(name)) = (&settings.device_id, &settings.device_name)
            && !context.outputs.iter().any(|(output, _)| output == id)
        {
            let mut named = context.outputs.iter().filter(|(_, n)| n == name);
            if let (Some((found, _)), None) = (named.next(), named.next()) {
                settings.device_id = Some(found.clone());
                renamed = true;
            }
        }
        state.context = context;
        if renamed {
            let settings = state.settings.clone();
            drop(state);
            self.save(&settings);
        }
    }

    pub fn state(&self) -> OutputState {
        let state = lock(&self.state);
        let problem = match target(&state.settings, &state.context, false, state.stopping) {
            Err(why) if state.settings.enabled => Some(why),
            _ => None,
        };
        OutputState {
            enabled: state.settings.enabled,
            device_id: state.settings.device_id.clone(),
            device_name: state.settings.device_name.clone(),
            available: self.mover.is_some() && state.unavailable.is_none(),
            problem,
            error: state.unavailable.clone().or_else(|| {
                self.mover
                    .is_none()
                    .then(|| "This engine can't change apps' outputs.".to_owned())
            }),
            moved: state
                .settings
                .moved
                .iter()
                .filter(|m| m.off_speakers())
                .map(|m| m.exe.clone())
                .collect(),
        }
    }

    /// Every app yap may have changed and not put back yet, including those
    /// a failed change may have left anywhere.
    pub fn changed(&self) -> Vec<String> {
        lock(&self.state)
            .settings
            .moved
            .iter()
            .map(|m| m.exe.clone())
            .collect()
    }

    /// Applies a change from the app. Turning it on or choosing a device
    /// tries Windows again after it failed.
    pub fn configure(&self, patch: OutputPatch) -> Result<(), String> {
        let mut state = lock(&self.state);
        if let Some(id) = patch.device_id.as_deref()
            && !id.is_empty()
            && let Some(why) = state.context.blocked(id)
        {
            return Err(why.to_owned());
        }
        if let Some(enabled) = patch.enabled {
            state.settings.enabled = enabled;
        }
        if let Some(id) = patch.device_id {
            state.settings.device_id = Some(id).filter(|id| !id.is_empty());
            state.settings.device_name = patch.device_name.filter(|n| !n.is_empty());
        }
        state.unavailable = None;
        state.retry.clear();
        state.errors.clear();
        let settings = state.settings.clone();
        drop(state);
        self.save(&settings);
        Ok(())
    }

    /// Whether `exe` plays to the quiet output now.
    pub fn is_moved(&self, exe: &str) -> bool {
        lock(&self.state)
            .settings
            .moved
            .iter()
            .any(|m| m.exe == exe && m.off_speakers())
    }

    /// The last failure for `exe`.
    pub fn error(&self, exe: &str) -> Option<String> {
        lock(&self.state).errors.get(exe).cloned()
    }

    /// Moves and puts back apps to match `apps`. Blocks on child processes;
    /// call it away from the async runtime.
    pub fn sync(&self, apps: &[AppView]) {
        let Some(mover) = self.mover.as_deref() else {
            return;
        };
        let _work = lock(&self.work);
        let actions = {
            let state = lock(&self.state);
            let target = target(
                &state.settings,
                &state.context,
                state.unavailable.is_some(),
                state.stopping,
            )
            .ok();
            let now = Instant::now();
            plan(&state.settings.moved, target.as_deref(), apps, |exe| {
                state.retry.get(exe).is_some_and(|at| *at > now)
            })
        };
        for action in actions {
            let (exe, moving) = match &action {
                Action::Move { exe, device } => (exe, Some(device.as_str())),
                Action::Restore { exe } => (exe, None),
            };
            let Some(app) = apps.iter().find(|a| &a.exe == exe) else {
                continue;
            };
            let record = {
                let state = lock(&self.state);
                let mut moved = state.settings.moved.iter();
                moved.find(|m| &m.exe == exe).cloned()
            };
            let result = if let Some(device) = moving {
                // Saved first: if the engine dies mid-change, the next start
                // still knows to put the app back.
                let mut state = lock(&self.state);
                state.settings.moved.retain(|m| &m.exe != exe);
                state.settings.moved.push(MovedApp {
                    exe: exe.clone(),
                    device_id: device.to_owned(),
                    before: record.as_ref().and_then(|m| m.before.clone()),
                });
                let settings = state.settings.clone();
                drop(state);
                self.save(&settings);
                mover.move_app(&app.pids, Some(device))
            } else {
                let before = record.as_ref().and_then(|m| m.before.as_deref());
                match mover.move_app(&app.pids, before) {
                    // Windows may refuse a device that is gone.
                    Err(AppOutputError::Failed(_)) if before.is_some() => {
                        mover.move_app(&app.pids, None)
                    }
                    result => result,
                }
            };
            let mut state = lock(&self.state);
            match result {
                Ok(changed) => {
                    state.errors.remove(exe);
                    state.retry.remove(exe);
                    if moving.is_none() {
                        state.settings.moved.retain(|m| &m.exe != exe);
                    } else if record.is_none()
                        // Once moved, what it is set to is yap's doing.
                        && let Some(moved) = state.settings.moved.iter_mut().find(|m| &m.exe == exe)
                    {
                        moved.before = changed.before.filter(|id| Some(id.as_str()) != moving);
                    }
                }
                Err(error) => {
                    if let AppOutputError::Unavailable(message) = &error {
                        state.unavailable = Some(message.clone());
                    } else if error != AppOutputError::NoSession {
                        state.errors.insert(exe.clone(), error.to_string());
                    }
                    state
                        .retry
                        .insert(exe.clone(), Instant::now() + RETRY_AFTER);
                    if moving.is_some() {
                        if error == AppOutputError::NoSession {
                            // Windows refused every process before changing anything.
                            state.settings.moved.retain(|m| &m.exe != exe);
                        } else if let Some(moved) =
                            state.settings.moved.iter_mut().find(|m| &m.exe == exe)
                        {
                            // One role may have moved before the failure: put it back later.
                            moved.device_id.clear();
                        }
                    }
                }
            }
            let unavailable = state.unavailable.is_some();
            let settings = state.settings.clone();
            drop(state);
            self.save(&settings);
            if unavailable {
                // Further calls would fail the same way.
                break;
            }
        }
    }

    /// Puts every moved app that runs back where it was, and stops
    /// moving apps: the engine is exiting.
    pub fn restore_all(&self, apps: &[AppView]) {
        {
            let mut state = lock(&self.state);
            state.stopping = true;
            state.retry.clear();
        }
        let apps: Vec<AppView> = apps
            .iter()
            .map(|app| AppView {
                wanted: false,
                ..app.clone()
            })
            .collect();
        self.sync(&apps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Records each call and answers from a script.
    #[derive(Default)]
    struct FakeMover {
        calls: Mutex<Vec<(Vec<u32>, Option<String>)>>,
        answer: Mutex<Option<AppOutputError>>,
        /// What the app was set to.
        before: Mutex<Option<String>>,
    }

    impl Mover for Arc<FakeMover> {
        fn move_app(&self, pids: &[u32], device: Option<&str>) -> Result<Changed, AppOutputError> {
            lock(&self.calls).push((pids.to_vec(), device.map(str::to_owned)));
            match lock(&self.answer).clone() {
                Some(error) => Err(error),
                None => Ok(Changed {
                    pid: pids[0],
                    before: lock(&self.before).clone(),
                }),
            }
        }
    }

    fn context() -> OutputContext {
        OutputContext {
            outputs: vec![
                ("quiet".into(), "CABLE-B Input".into()),
                ("cable".into(), "CABLE Input".into()),
                ("speakers".into(), "Speakers".into()),
            ],
            blocked: vec![
                ("cable".into(), "That's where your mic goes."),
                ("speakers".into(), "You hear that output."),
            ],
        }
    }

    fn app(exe: &str, wanted: bool, pids: &[u32]) -> AppView {
        AppView {
            exe: exe.into(),
            wanted,
            pids: pids.to_vec(),
        }
    }

    fn output(path: Option<PathBuf>) -> (AppOutput, Arc<FakeMover>) {
        let fake = Arc::new(FakeMover::default());
        let output = AppOutput::open(path, Some(Box::new(Arc::clone(&fake))));
        output.set_context(context());
        (output, fake)
    }

    fn on(output: &AppOutput) {
        output
            .configure(OutputPatch {
                enabled: Some(true),
                device_id: Some("quiet".into()),
                device_name: Some("CABLE-B Input".into()),
            })
            .unwrap();
    }

    fn calls(fake: &FakeMover) -> Vec<(Vec<u32>, Option<String>)> {
        std::mem::take(&mut *lock(&fake.calls))
    }

    #[test]
    fn it_is_off_until_the_user_turns_it_on() {
        let (output, fake) = output(None);
        output.sync(&[app("spotify.exe", true, &[10])]);
        assert!(calls(&fake).is_empty());
        let state = output.state();
        assert!(!state.enabled && state.problem.is_none() && state.available);
        // On without a device: nothing moves, and the app says what's missing.
        output
            .configure(OutputPatch {
                enabled: Some(true),
                ..OutputPatch::default()
            })
            .unwrap();
        output.sync(&[app("spotify.exe", true, &[10])]);
        assert!(calls(&fake).is_empty());
        assert!(output.state().problem.unwrap().contains("Choose"));
    }

    #[test]
    fn marked_apps_move_while_captured_and_come_back_after() {
        let (output, fake) = output(None);
        on(&output);
        // Not marked, or marked but not running: nothing to do.
        output.sync(&[app("game.exe", false, &[5]), app("spotify.exe", true, &[])]);
        assert!(calls(&fake).is_empty());
        output.sync(&[app("spotify.exe", true, &[11, 10])]);
        assert_eq!(calls(&fake), vec![(vec![11, 10], Some("quiet".into()))]);
        assert!(output.is_moved("spotify.exe"));
        // Already there: no second call.
        output.sync(&[app("spotify.exe", true, &[11, 10])]);
        assert!(calls(&fake).is_empty());
        // Its capture stops (audio stopped, or the route was turned off).
        output.sync(&[app("spotify.exe", false, &[10])]);
        assert_eq!(calls(&fake), vec![(vec![10], None)]);
        assert!(!output.is_moved("spotify.exe"));
    }

    #[test]
    fn an_app_that_closed_is_put_back_when_it_runs_again() {
        let (output, fake) = output(None);
        on(&output);
        output.sync(&[app("spotify.exe", true, &[10])]);
        calls(&fake);
        output
            .configure(OutputPatch {
                enabled: Some(false),
                ..OutputPatch::default()
            })
            .unwrap();
        output.sync(&[app("spotify.exe", false, &[])]);
        assert!(calls(&fake).is_empty());
        assert!(output.is_moved("spotify.exe"));
        output.sync(&[app("spotify.exe", false, &[20])]);
        assert_eq!(calls(&fake), vec![(vec![20], None)]);
        assert!(output.state().moved.is_empty());
    }

    #[test]
    fn an_app_goes_back_to_the_output_the_user_chose_for_it() {
        let (output, fake) = output(None);
        on(&output);
        // On the Music channel of a GoXLR, say.
        *lock(&fake.before) = Some("music".into());
        output.sync(&[app("spotify.exe", true, &[10])]);
        // Another quiet output: where yap had put it is not the user's choice.
        *lock(&fake.before) = Some("quiet".into());
        let mut other = context();
        other.outputs.push(("spare".into(), "Line 2".into()));
        output.set_context(other);
        output
            .configure(OutputPatch {
                device_id: Some("spare".into()),
                ..OutputPatch::default()
            })
            .unwrap();
        output.sync(&[app("spotify.exe", true, &[10])]);
        calls(&fake);
        output.sync(&[app("spotify.exe", false, &[10])]);
        assert_eq!(calls(&fake), vec![(vec![10], Some("music".into()))]);
        assert!(output.state().moved.is_empty());
    }

    #[test]
    fn an_app_whose_old_output_is_gone_goes_to_the_windows_default() {
        let (output, fake) = output(None);
        on(&output);
        *lock(&fake.before) = Some("music".into());
        output.sync(&[app("spotify.exe", true, &[10])]);
        calls(&fake);
        *lock(&fake.answer) = Some(AppOutputError::Failed("no such device".into()));
        output.sync(&[app("spotify.exe", false, &[10])]);
        let tried = [Some("music".to_owned()), None];
        assert_eq!(calls(&fake), tried.map(|device| (vec![10], device)));
    }

    #[test]
    fn a_record_from_before_outputs_were_remembered_still_loads() {
        let saved = r#"{"moved":[{"exe":"spotify.exe","deviceId":"quiet"}]}"#;
        let settings: OutputSettings = serde_json::from_str(saved).unwrap();
        assert_eq!(settings.moved[0].before, None);
    }

    #[test]
    fn moved_apps_survive_a_crash_and_are_put_back() {
        let folder = std::env::temp_dir().join(format!("yap-app-output-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("app-output.json");
        let _ = std::fs::remove_file(&path);
        {
            let (output, _fake) = output(Some(path.clone()));
            on(&output);
            output.sync(&[app("spotify.exe", true, &[10])]);
            // The engine dies here: nothing is put back.
        }
        let (output, fake) = output(Some(path.clone()));
        assert!(output.is_moved("spotify.exe"));
        assert!(output.state().enabled);
        // Still wanted after the restart: left where it is.
        output.sync(&[app("spotify.exe", true, &[30])]);
        assert!(calls(&fake).is_empty());
        output.restore_all(&[app("spotify.exe", true, &[30])]);
        assert_eq!(calls(&fake), vec![(vec![30], None)]);
        // Once stopping, nothing moves again.
        output.sync(&[app("spotify.exe", true, &[30])]);
        assert!(calls(&fake).is_empty());
        let saved: OutputSettings = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved.moved.is_empty() && saved.enabled);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_heard_or_missing_device_moves_nothing() {
        let (output, fake) = output(None);
        // The mic's own cable or the speakers are refused outright.
        let refused = output.configure(OutputPatch {
            enabled: Some(true),
            device_id: Some("cable".into()),
            device_name: None,
        });
        assert_eq!(refused.unwrap_err(), "That's where your mic goes.");
        on(&output);
        output.sync(&[app("spotify.exe", true, &[10])]);
        calls(&fake);
        // The quiet output becomes heard (say, the Windows default): apps go back.
        let mut heard = context();
        heard
            .blocked
            .push(("quiet".into(), "You hear that output."));
        output.set_context(heard);
        output.sync(&[app("spotify.exe", true, &[10])]);
        assert_eq!(calls(&fake), vec![(vec![10], None)]);
        assert_eq!(
            output.state().problem.as_deref(),
            Some("You hear that output.")
        );
        // Unplugged: apps stay on the speakers, and the app says why.
        let mut gone = context();
        gone.outputs.retain(|(id, _)| id != "quiet");
        output.set_context(gone);
        output.sync(&[app("spotify.exe", true, &[10])]);
        assert!(calls(&fake).is_empty());
        assert!(output.state().problem.unwrap().contains("isn't connected"));
        // Back under a new ID: found by name.
        let mut renamed = context();
        renamed.outputs[0].0 = "quiet-2".into();
        output.set_context(renamed);
        output.sync(&[app("spotify.exe", true, &[10])]);
        assert_eq!(calls(&fake), vec![(vec![10], Some("quiet-2".into()))]);
    }

    #[test]
    fn a_broken_interface_stops_the_feature_and_says_why() {
        let (output, fake) = output(None);
        on(&output);
        *lock(&fake.answer) = Some(AppOutputError::Unavailable("changed".into()));
        output.sync(&[app("a.exe", true, &[1]), app("b.exe", true, &[2])]);
        // One try, not one per app.
        assert_eq!(calls(&fake).len(), 1);
        let state = output.state();
        assert!(!state.available);
        assert_eq!(state.error.as_deref(), Some("changed"));
        assert!(state.moved.is_empty());
        output.sync(&[app("a.exe", true, &[1])]);
        assert!(calls(&fake).is_empty());
        // Turning it on again tries once more.
        *lock(&fake.answer) = None;
        on(&output);
        output.sync(&[app("a.exe", true, &[1])]);
        assert_eq!(calls(&fake).len(), 1);
        assert!(output.state().available);
    }

    #[test]
    fn a_failed_app_waits_before_the_next_try() {
        let (output, fake) = output(None);
        on(&output);
        *lock(&fake.answer) = Some(AppOutputError::Failed("refused".into()));
        output.sync(&[app("a.exe", true, &[1])]);
        assert_eq!(output.error("a.exe").as_deref(), Some("refused"));
        assert!(!output.is_moved("a.exe"));
        output.sync(&[app("a.exe", true, &[1])]);
        assert_eq!(calls(&fake).len(), 1);
        // The failure may have moved it part way: once unmarked, it is put back.
        assert_eq!(output.changed(), vec!["a.exe".to_owned()]);
        *lock(&fake.answer) = None;
        lock(&output.state).retry.clear();
        output.sync(&[app("a.exe", false, &[1])]);
        assert_eq!(calls(&fake), vec![(vec![1], None)]);
        assert!(output.changed().is_empty());
        // No sound open yet is not an error the user needs to see.
        *lock(&fake.answer) = Some(AppOutputError::NoSession);
        output.sync(&[app("b.exe", true, &[2])]);
        assert!(output.error("b.exe").is_none());
    }

    #[test]
    fn child_exits_are_read_safely() {
        let changed = |before: Option<&str>| Changed {
            pid: 42,
            before: before.map(str::to_owned),
        };
        assert_eq!(child_result(Some(0), "42", ""), Ok(changed(None)));
        assert_eq!(
            child_result(Some(0), "42\r\nmusic", ""),
            Ok(changed(Some("music")))
        );
        assert!(matches!(
            child_result(Some(0), "", ""),
            Err(AppOutputError::Failed(_))
        ));
        assert_eq!(
            child_result(Some(1), "", "nope"),
            Err(AppOutputError::Failed("nope".into()))
        );
        assert_eq!(
            child_result(Some(3), "", "gone"),
            Err(AppOutputError::Unavailable("gone".into()))
        );
        assert_eq!(
            child_result(Some(4), "", ""),
            Err(AppOutputError::NoSession)
        );
        // An access violation inside a changed interface.
        assert!(matches!(
            child_result(Some(0xC000_0005_u32 as i32), "", ""),
            Err(AppOutputError::Unavailable(m)) if m.contains("0xc0000005")
        ));
        assert!(matches!(
            child_result(None, "", ""),
            Err(AppOutputError::Unavailable(_))
        ));
    }

    #[test]
    fn settings_files_without_it_are_off() {
        let settings: OutputSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, OutputSettings::default());
        assert!(!settings.enabled);
    }

    #[test]
    fn the_child_rejects_bad_arguments_without_calling_windows() {
        assert_eq!(run_child(&[]), 2);
        assert_eq!(run_child(&["default".into(), "x".into()]), 2);
    }
}
