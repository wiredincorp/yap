//! Per-plugin crash quarantine, proven against a real VST3 binary that crashes
//! on request: the deliberate-crash fixture in `engine/vst3-crash-fixture`.
//!
//! The fixture is built on demand into `bench/tmp/vst3-crash-fixture` (like
//! the gain fixture, it is never committed as a binary), or taken from
//! `YAP_VST3_CRASH_FIXTURE` when that points at a built DLL.
//!
//! * A contained crash (access violation on the audio thread) bypasses only
//!   that instance; the other plugin keeps processing, numerically.
//! * A crash that kills the engine (abort on the plugin thread) quarantines
//!   only that instance on the next start; the other one loads again.
//! * Through the control protocol with live audio (skipped without devices),
//!   the quarantine is reported in `audio.state` while audio keeps running.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use micchain_core::chain::{
    ChainConfig, ChainProcessor, EffectConfig, EffectKind, MAX_BLOCK_FRAMES, PluginRef,
};
use micchain_engine::host::PluginHost;
use micchain_engine::plugin_chain::PluginManager;
use micchain_engine::server::{Server, ServerConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;

const CLASS: &str = "43706179617268734669787475726550";
const FIXTURE_ENV: &str = "YAP_VST3_CRASH_FIXTURE";
/// Set (to a settings folder) when this test binary runs as the engine that
/// is meant to crash; see [`crashing_engine_child`].
const CHILD_ENV: &str = "YAP_QUARANTINE_CHILD_FOLDER";
const EDITOR_ENV: &str = "YAP_CRASH_FIXTURE_EDITOR";

const GAIN: u32 = 0;
const CRASH: u32 = 1;
const ACCESS_VIOLATION: f64 = 1.0 / 3.0;
const ABORT_IN_CONTROLLER: f64 = 1.0;

const RATE: u32 = 48_000;
const TIMEOUT: Duration = Duration::from_secs(20);

/// The deliberate-crash fixture DLL, built once per test process.
fn crash_fixture() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            if let Ok(path) = std::env::var(FIXTURE_ENV) {
                return PathBuf::from(path);
            }
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let target = root.join("bench/tmp/vst3-crash-fixture");
            let status = Command::new(env!("CARGO"))
                .args([
                    "build",
                    "--quiet",
                    "-p",
                    "yap-vst3-crash-fixture",
                    "--target-dir",
                ])
                .arg(&target)
                .current_dir(&root)
                .status()
                .expect("cargo runs");
            assert!(status.success(), "the crash fixture builds");
            let dll = target.join("debug/yap_crash_fixture.dll");
            assert!(dll.is_file(), "{} exists", dll.display());
            std::fs::canonicalize(&dll)
                .map(|path| {
                    // Plain drive paths only (see VST3-HOSTING.md, Safety 3).
                    PathBuf::from(path.to_string_lossy().trim_start_matches(r"\\?\"))
                })
                .unwrap_or(dll)
        })
        .clone()
}

fn temp_folder(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let folder = std::env::temp_dir().join(format!(
        "yap-quarantine-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn plugin_effect(fixture: &Path, id: &str) -> EffectConfig {
    EffectConfig {
        kind: EffectKind::Plugin,
        plugin: Some(PluginRef {
            id: id.into(),
            path: fixture.to_string_lossy().into_owned(),
            class_id: CLASS.into(),
            name: format!("crash fixture ({id})"),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn rms(block: &[f32]) -> f32 {
    (block.iter().map(|v| v * v).sum::<f32>() / block.len() as f32).sqrt()
}

/// Runs the chain like the capture thread does, on another thread, and
/// returns the level of the last block (input: a constant 0.5).
fn run(mut processor: ChainProcessor, blocks: usize) -> (ChainProcessor, f32) {
    std::thread::spawn(move || {
        let mut level = 0.0;
        for _ in 0..blocks {
            let mut block = vec![0.5f32; MAX_BLOCK_FRAMES * 2];
            processor.process(&mut block);
            level = rms(&block);
        }
        (processor, level)
    })
    .join()
    .expect("processing survives the plugin crash")
}

fn assert_level(level: f32, expected: f32, what: &str) {
    assert!(
        (level - expected).abs() < 1e-4,
        "{what}: expected {expected}, got {level}"
    );
}

#[tokio::test]
async fn a_crashing_plugin_is_bypassed_while_the_rest_of_the_chain_keeps_processing() {
    let fixture = crash_fixture();
    let folder = temp_folder("contained");
    let chain = ChainConfig {
        bypassed: false,
        effects: vec![
            plugin_effect(&fixture, "crasher"),
            plugin_effect(&fixture, "survivor"),
        ],
    };
    let (events, _receiver) = broadcast::channel(256);
    let host = PluginHost::start(events).expect("plugin thread starts");
    let mut manager = PluginManager::new(host.clone(), Some(folder.clone()), None);
    assert!(manager.sync(&chain).await.is_empty());
    let statuses = manager.statuses(&chain);
    assert!(
        statuses.iter().all(|s| s.loaded && !s.quarantined),
        "{statuses:?}"
    );

    // A list parameter carries the name of every choice for yap's dropdown;
    // a continuous one carries none. The fixture describes no units.
    let parameters = host.parameters("survivor").await.unwrap();
    let crash = parameters.iter().find(|p| p.id == CRASH).unwrap();
    assert_eq!(crash.step_count, 3);
    assert_eq!(crash.steps.len(), 4, "{:?}", crash.steps);
    assert_eq!(crash.steps[0], "Off");
    assert_eq!(crash.steps[3], "Abort in controller");
    let gain = parameters.iter().find(|p| p.id == GAIN).unwrap();
    assert!(gain.steps.is_empty() && gain.unit.is_empty() && !gain.is_list);

    // Each instance halves the signal, so the output shows which ones run.
    host.set_parameter("crasher", GAIN, 0.5).await.unwrap();
    host.set_parameter("survivor", GAIN, 0.5).await.unwrap();
    let update = manager.update(&chain, RATE, &[]).await.expect("nodes");
    let mut processor = ChainProcessor::new(update.chain.clone(), RATE);
    processor.apply(update);
    let (processor, level) = run(processor, 4);
    assert_level(level, 0.125, "both plugins process");

    // The crasher raises an access violation inside `process`.
    host.set_parameter("crasher", CRASH, ACCESS_VIOLATION)
        .await
        .unwrap();
    let (processor, level) = run(processor, 4);
    assert_level(
        level,
        0.25,
        "the crasher is bypassed and the survivor still processes",
    );

    let faulted = manager.take_faults();
    assert_eq!(faulted, ["crasher"]);
    assert!(manager.take_faults().is_empty(), "reported once");
    let statuses = manager.statuses(&chain);
    let crasher = &statuses[0];
    assert!(crasher.quarantined && !crasher.loaded, "{crasher:?}");
    let reason = crasher.error.as_deref().unwrap();
    assert!(reason.contains("access violation 0xC0000005"), "{reason}");
    let survivor = &statuses[1];
    assert!(survivor.loaded && !survivor.quarantined && survivor.error.is_none());

    // The crashed instance is never called again.
    let refused = host.parameters("crasher").await.unwrap_err();
    assert!(refused.contains("crashed"), "{refused}");
    assert!(!host.states().await.contains_key("crasher"));

    // The survivor still takes edits and processes them.
    host.set_parameter("survivor", GAIN, 0.25).await.unwrap();
    let (mut processor, level) = run(processor, 4);
    assert_level(level, 0.125, "the survivor follows a new edit");

    // Clearing the crasher's slot and releasing it leaves the survivor alone.
    let update = manager.update(&chain, RATE, &faulted).await.unwrap();
    processor.apply(update);
    let (processor, level) = run(processor, 4);
    assert_level(level, 0.125, "after the crashed node is removed");
    manager.release(faulted);
    drop(processor);
    manager.shutdown().await;

    // The quarantine outlives the engine; a retry loads a fresh instance.
    let (events, _receiver) = broadcast::channel(256);
    let host = PluginHost::start(events).expect("plugin thread starts");
    let mut manager = PluginManager::new(host.clone(), Some(folder.clone()), None);
    manager.sync(&chain).await;
    let statuses = manager.statuses(&chain);
    assert!(
        statuses[0].quarantined && !statuses[0].loaded,
        "{statuses:?}"
    );
    assert!(statuses[1].loaded, "{statuses:?}");
    assert!(manager.resume(Some("crasher")));
    manager.sync(&chain).await;
    let statuses = manager.statuses(&chain);
    assert!(
        statuses.iter().all(|s| s.loaded && !s.quarantined),
        "{statuses:?}"
    );
    assert!(!folder.join("plugins-quarantined.json").exists());
    manager.shutdown().await;
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn a_plugin_that_kills_the_engine_is_the_only_one_quarantined_after_restart() {
    assert_restart_quarantine(false).await;
}

#[tokio::test]
async fn a_crash_in_an_editor_child_window_quarantines_only_its_plugin_after_restart() {
    assert_restart_quarantine(true).await;
}

async fn assert_restart_quarantine(editor: bool) {
    let fixture = crash_fixture();
    let folder = temp_folder("restart");
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "crashing_engine_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, &folder)
        .env(FIXTURE_ENV, &fixture)
        .env_remove(EDITOR_ENV);
    if editor {
        child.env(EDITOR_ENV, "1");
    }
    let status = child.status().expect("the child engine starts");
    assert!(
        !status.success(),
        "the fixture should have ended the child engine: {status}"
    );
    assert!(
        folder.join("plugins-active.marker").exists(),
        "the child died with plugins loaded"
    );

    let server = RunningServer::start(Some(folder.join("settings.json")));
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello", "params": { "client": "test", "protocolVersion": 2 } }))
        .await;
    let capabilities = hello["result"]["capabilities"].to_string();
    assert!(capabilities.contains("plugins.quarantine.v1"), "{hello}");

    let state = client
        .request(json!({ "id": 2, "method": "audio.getState" }))
        .await["result"]
        .clone();
    assert_eq!(
        state["pluginsSuspended"],
        Value::Null,
        "not all plugins pause: {state}"
    );
    let crasher = &state["plugins"][0];
    assert_eq!(crasher["id"], "crasher");
    assert_eq!(crasher["quarantined"], true, "{state}");
    assert_eq!(crasher["loaded"], false, "{state}");
    assert!(
        crasher["error"].as_str().unwrap().contains("crashed yap"),
        "{state}"
    );
    let survivor = &state["plugins"][1];
    assert_eq!(survivor["id"], "survivor");
    assert_eq!(survivor["loaded"], true, "{state}");
    assert_eq!(survivor["quarantined"], false, "{state}");

    // Retrying just that instance loads it again.
    let retried = client
        .request(json!({ "id": 3, "method": "plugins.resume", "params": { "id": "crasher" } }))
        .await["result"]
        .clone();
    assert_eq!(retried["plugins"][0]["loaded"], true, "{retried}");
    assert_eq!(retried["plugins"][0]["quarantined"], false, "{retried}");
    assert_eq!(retried["plugins"][1]["loaded"], true, "{retried}");
    server.stop().await;
    let _ = std::fs::remove_dir_all(&folder);
}

/// Not a test on its own: the engine that the restart test above runs in a
/// child process (this same binary). Without its environment it does nothing.
#[tokio::test]
async fn crashing_engine_child() {
    let Some(folder) = std::env::var_os(CHILD_ENV) else {
        return;
    };
    let fixture = crash_fixture();
    let server = RunningServer::start(Some(PathBuf::from(folder).join("settings.json")));
    let mut client = Client::connect(&server.pipe_name).await;
    let set = client
        .request(json!({ "id": 1, "method": "chain.set", "params": {
            "bypassed": false,
            "effects": [
                serde_json::to_value(plugin_effect(&fixture, "crasher")).unwrap(),
                serde_json::to_value(plugin_effect(&fixture, "survivor")).unwrap(),
            ]
        } }))
        .await;
    assert_eq!(set["result"]["plugins"][0]["loaded"], true, "{set}");
    assert_eq!(set["result"]["plugins"][1]["loaded"], true, "{set}");
    let trigger = if std::env::var_os(EDITOR_ENV).is_some() {
        // The view posts to its child HWND. The crash happens once
        // the attach request returns to the plugin thread's message loop.
        json!({ "id": 2, "method": "plugins.openEditor", "params": { "id": "crasher" } })
    } else {
        json!({
            "id": 2, "method": "plugins.setParameter",
            "params": { "id": "crasher", "paramId": CRASH, "value": ABORT_IN_CONTROLLER }
        })
    };
    client.send_line(&trigger.to_string()).await;
    tokio::time::sleep(TIMEOUT).await;
    panic!("the fixture did not end the engine");
}

/// Live audio through the control protocol. Skipped without audio devices.
#[tokio::test]
async fn a_live_plugin_crash_is_reported_while_audio_keeps_running() {
    let fixture = crash_fixture();
    let server = RunningServer::start(None);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "muted": true } }))
        .await;
    let set = client
        .request(json!({ "id": 2, "method": "chain.set", "params": {
            "bypassed": false,
            "effects": [
                serde_json::to_value(plugin_effect(&fixture, "crasher")).unwrap(),
                serde_json::to_value(plugin_effect(&fixture, "survivor")).unwrap(),
            ]
        } }))
        .await;
    assert_eq!(set["result"]["plugins"][0]["loaded"], true, "{set}");
    let started = client
        .request(json!({ "id": 3, "method": "audio.start" }))
        .await;
    if started["result"]["status"] != "running" {
        eprintln!("no audio devices here; the contained crash is covered without them");
        server.stop().await;
        return;
    }
    client
        .request(json!({
            "id": 4,
            "method": "plugins.setParameter",
            "params": { "id": "crasher", "paramId": CRASH, "value": ACCESS_VIOLATION }
        }))
        .await;
    let deadline = Instant::now() + TIMEOUT;
    let state = loop {
        assert!(Instant::now() < deadline, "no quarantine was reported");
        let state = client.next_event("audio.state").await;
        if state["plugins"][0]["quarantined"] == true {
            break state;
        }
    };
    assert_eq!(state["status"], "running", "audio keeps running: {state}");
    assert_eq!(state["pluginsSuspended"], Value::Null);
    assert_eq!(state["plugins"][0]["loaded"], false);
    assert!(
        state["plugins"][0]["error"]
            .as_str()
            .unwrap()
            .contains("access violation"),
        "{state}"
    );
    assert_eq!(state["plugins"][1]["loaded"], true, "{state}");
    assert_eq!(state["plugins"][1]["quarantined"], false, "{state}");
    let survivor = client
        .request(json!({
            "id": 5,
            "method": "plugins.setParameter",
            "params": { "id": "survivor", "paramId": GAIN, "value": 0.5 }
        }))
        .await;
    assert!(survivor["result"]["text"].is_string(), "{survivor}");

    // A retry gets a fresh instance once the crashed one is out of the path.
    let mut reloaded = false;
    for attempt in 0..40 {
        let retried = client
            .request(json!({ "id": 100 + attempt, "method": "plugins.resume", "params": { "id": "crasher" } }))
            .await;
        if retried["result"]["plugins"][0]["loaded"] == true {
            assert_eq!(retried["result"]["status"], "running");
            reloaded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(reloaded, "the crashed instance could be retried");
    client
        .request(json!({ "id": 6, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

// ---- A minimal control-protocol client, as in control_protocol.rs --------

fn unique_pipe_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        r"\\.\pipe\MicChain.Engine.quarantine-test.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

struct RunningServer {
    pipe_name: String,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<io::Result<()>>,
}

impl RunningServer {
    fn start(settings_path: Option<PathBuf>) -> Self {
        let pipe_name = unique_pipe_name();
        let server = Server::bind(ServerConfig {
            pipe_name: pipe_name.clone(),
            exit_when_idle: false,
            settings_path,
            plugin_probe: Some(PathBuf::from(env!("CARGO_BIN_EXE_yap-engine"))),
        })
        .expect("server binds");
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        Self {
            pipe_name,
            stop: Some(stop),
            task,
        }
    }

    async fn stop(mut self) {
        let _ = self.stop.take().expect("not stopped yet").send(());
        tokio::time::timeout(TIMEOUT, self.task)
            .await
            .expect("server stops promptly")
            .expect("server task does not panic")
            .expect("server exits cleanly");
    }
}

struct Client {
    reader: BufReader<ReadHalf<NamedPipeClient>>,
    writer: WriteHalf<NamedPipeClient>,
}

impl Client {
    async fn connect(pipe_name: &str) -> Self {
        const ERROR_PIPE_BUSY: i32 = 231;
        let pipe = loop {
            match ClientOptions::new().open(pipe_name) {
                Ok(pipe) => break pipe,
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(error) => panic!("client connects: {error}"),
            }
        };
        let (reader, writer) = tokio::io::split(pipe);
        Self {
            reader: BufReader::new(reader),
            writer,
        }
    }

    async fn send_line(&mut self, line: &str) {
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.write_all(b"\n").await.unwrap();
    }

    async fn read_message(&mut self) -> Value {
        let mut line = String::new();
        let read = tokio::time::timeout(TIMEOUT, self.reader.read_line(&mut line))
            .await
            .expect("engine replies promptly")
            .expect("pipe stays readable");
        assert!(read > 0, "engine closed the pipe");
        serde_json::from_str(&line).expect("engine sends valid JSON")
    }

    /// Audio starts without ASIO: a test engine must not open an interface's
    /// ASIO driver that a live yap may be streaming on.
    async fn request(&mut self, request: Value) -> Value {
        if request["method"] == "audio.start" {
            let reply = Box::pin(self.request(json!({
                "id": 9_000_000,
                "method": "audio.configure",
                "params": { "enginePreset": "custom", "asio": false }
            })))
            .await;
            assert!(reply["error"].is_null(), "{reply}");
        }
        self.send_line(&request.to_string()).await;
        loop {
            let message = self.read_message().await;
            if message.get("event").is_none() {
                return message;
            }
        }
    }

    async fn next_event(&mut self, name: &str) -> Value {
        loop {
            let message = self.read_message().await;
            if message["event"] == name {
                return message["data"].clone();
            }
        }
    }
}
