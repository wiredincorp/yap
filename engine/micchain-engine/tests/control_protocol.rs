//! Drives the engine's control server through a real named pipe, the same way
//! the UI does. These run against the machine's actual audio stack and only
//! assert things that hold on any machine.

use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use micchain_engine::server::{Server, ServerConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;

/// How long a reply may take: the app's own deadline for every request.
/// Opening devices takes this long at worst. An ASIO driver another app holds
/// (the Audient EVO8's, while yap runs) takes 5 to 12 seconds to refuse.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Tests that open the machine's audio devices take turns. They share its
/// interface, and in one process its ASIO driver too, so one test's start or
/// stop would delay another's replies or stop its streams.
static AUDIO_DEVICES: Mutex<()> = Mutex::const_new(());

fn unique_pipe_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        r"\\.\pipe\MicChain.Engine.test.{}.{}",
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
    fn start(exit_when_idle: bool) -> Self {
        Self::start_with(exit_when_idle, None)
    }

    fn start_with(exit_when_idle: bool, settings_path: Option<std::path::PathBuf>) -> Self {
        let pipe_name = unique_pipe_name();
        let server = Server::bind(ServerConfig {
            pipe_name: pipe_name.clone(),
            exit_when_idle,
            settings_path,
            plugin_probe: None,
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
        // ERROR_PIPE_BUSY: every instance is taken until the server stands up
        // the next one. Clients are expected to retry, as the UI's client does.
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

    /// Sends a request and returns its response, skipping any events that
    /// arrive in between. Audio starts without ASIO: a test engine must not
    /// open an interface's ASIO driver that a live yap may be streaming on.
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

    /// Reads until the named event arrives and returns its data.
    async fn next_event(&mut self, name: &str) -> Value {
        loop {
            let message = self.read_message().await;
            if message["event"] == name {
                return message["data"].clone();
            }
        }
    }
}

#[tokio::test]
async fn hello_reports_engine_identity_and_protocol_version() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;

    let reply = client
        .request(json!({ "id": 7, "method": "engine.hello" }))
        .await;

    assert_eq!(reply["id"], 7);
    assert_eq!(reply["result"]["engine"], "yap-engine");
    assert_eq!(reply["result"]["protocol"], 2);
    assert_eq!(reply["result"]["pid"], std::process::id());
    server.stop().await;
}

#[tokio::test]
async fn large_presets_round_trip() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({"id":1,"method":"engine.hello"}))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("presets.large.v1"))
    );

    let mut text =
        r#"{"version":1,"name":"large","chain":{"bypassed":false,"effects":[]}}"#.to_owned();
    text.push_str(&"\t".repeat(9 * 1024 * 1024));
    let import = |s: &str| json!({"id":2,"method":"presets.import","params":{"json":s}});
    let saved = client.request(import(&text)).await;
    assert_eq!(saved["result"]["names"], json!(["large"]));
    let export = client
        .request(json!({"id":3,"method":"presets.export","params":{"name":"large"}}))
        .await;
    assert!(export["result"]["json"].as_str() == Some(&text));
    let loaded = client
        .request(json!({"id":4,"method":"presets.load","params":{"name":"large"}}))
        .await;
    assert_eq!(loaded["result"]["settings"]["chain"]["bypassed"], false);
    server.stop().await;
}

#[tokio::test]
async fn devices_list_returns_well_formed_devices() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;

    let reply = client
        .request(json!({ "id": 1, "method": "devices.list", "params": {} }))
        .await;

    assert_eq!(reply["id"], 1);
    let devices = reply["result"]["devices"]
        .as_array()
        .expect("result carries a device array");
    for device in devices {
        assert!(device["id"].is_string());
        assert!(device["name"].is_string());
        assert!(matches!(
            device["flow"].as_str(),
            Some("capture" | "render")
        ));
        assert!(device["isDefault"].is_boolean());
        assert!(device["isDefaultCommunications"].is_boolean());
    }
    server.stop().await;
}

#[tokio::test]
async fn errors_are_reported_without_dropping_the_connection() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;

    let unknown = client
        .request(json!({ "id": 2, "method": "nope.nothing" }))
        .await;
    assert_eq!(unknown["id"], 2);
    assert_eq!(unknown["error"]["code"], "unknown_method");

    client.send_line("this is not json").await;
    let malformed = client.read_message().await;
    assert_eq!(malformed["id"], Value::Null);
    assert_eq!(malformed["error"]["code"], "invalid_request");

    let still_alive = client
        .request(json!({ "id": 3, "method": "engine.hello" }))
        .await;
    assert_eq!(still_alive["id"], 3);
    server.stop().await;
}

#[tokio::test]
async fn serves_several_clients_at_once() {
    let server = RunningServer::start(false);
    let mut first = Client::connect(&server.pipe_name).await;
    let mut second = Client::connect(&server.pipe_name).await;

    let second_reply = second
        .request(json!({ "id": 20, "method": "engine.hello" }))
        .await;
    let first_reply = first
        .request(json!({ "id": 10, "method": "engine.hello" }))
        .await;

    assert_eq!(first_reply["id"], 10);
    assert_eq!(second_reply["id"], 20);
    server.stop().await;
}

#[tokio::test]
async fn a_second_engine_cannot_claim_the_same_pipe() {
    let server = RunningServer::start(false);

    let second = Server::bind(ServerConfig {
        pipe_name: server.pipe_name.clone(),
        exit_when_idle: false,
        settings_path: None,
        plugin_probe: None,
    });

    let error = second.err().expect("second bind is rejected");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    server.stop().await;
}

#[tokio::test]
async fn exit_when_idle_stops_the_engine_after_the_last_client_leaves() {
    let server = RunningServer::start(true);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;

    drop(client);

    tokio::time::timeout(TIMEOUT, server.task)
        .await
        .expect("engine exits once idle")
        .expect("server task does not panic")
        .expect("engine exits cleanly");
}

#[tokio::test]
async fn audio_starts_out_stopped_with_default_settings() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;

    let reply = client
        .request(json!({ "id": 1, "method": "audio.getState" }))
        .await;

    let state = &reply["result"];
    assert_eq!(state["status"], "stopped");
    assert_eq!(state["error"], Value::Null);
    assert_eq!(state["streams"], Value::Null);
    assert_eq!(
        state["settings"],
        json!({
            "chain": { "bypassed": false, "effects": [] },
            "enabled": false,
            "captureDeviceId": null,
            "renderDeviceId": null,
            "headphones": {
                "enabled": false, "sourceDeviceId": null, "sourceDeviceName": null,
                "outputDeviceId": null, "outputDeviceName": null, "gainDb": 0.0,
                "chain": { "bypassed": false, "effects": [] },
                "routeWindowsOutput": false, "windowsOutputMoved": null
            },
            "captureDeviceName": null,
            "renderDeviceName": null,
            "monitorDeviceName": null,
            "captureChannel": null,
            "inputChannels": "mono",
            "gainDb": 0.0,
            "muted": true,
            "lowLatency": true,
            "asio": true,
            "asioDriver": null,
            "asioLongBuffer": false,
            "asioBuffer": "balanced",
            "exclusiveCapture": false,
            "exclusiveRender": false,
            "monitorEnabled": false,
            "monitorDeviceId": null,
            "monitorTap": "fullChain",
            "monitorDirect": false,
            "enginePreset": "auto",
            "marginMs": 1.0,
            "cableDelay": "estimate",
            "gainLock": false,
            "gainLockLevel": null
        })
    );
    // Off by default: nothing watches the Windows level of the input.
    assert_eq!(
        state["gainLock"],
        json!({
            "deviceId": null, "level": null, "restores": 0,
            "lastRestoredFrom": null, "error": null
        })
    );
    server.stop().await;
}

#[tokio::test]
async fn the_engine_preset_is_advertised_and_custom_options_are_kept() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("audio.engine.v1")),
        "{hello}"
    );

    let reply = client
        .request(json!({ "id": 2, "method": "audio.configure", "params": {
            "enginePreset": "custom", "marginMs": 3.5, "cableDelay": "measure", "asio": false
        }}))
        .await;
    let settings = &reply["result"]["settings"];
    assert_eq!(settings["enginePreset"], "custom", "{reply}");
    assert_eq!(settings["marginMs"], 3.5);
    assert_eq!(settings["cableDelay"], "measure");
    assert_eq!(settings["asio"], false);

    let reply = client
        .request(json!({ "id": 3, "method": "audio.configure", "params": { "marginMs": 80 } }))
        .await;
    assert!(reply["error"].is_object(), "{reply}");
    server.stop().await;
}

#[tokio::test]
async fn the_asio_buffer_choice_is_advertised_kept_and_checked() {
    // Audio stays off: no driver is opened, so no interface's buffer changes.
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("asio.buffer.v1")),
        "{hello}"
    );
    let reply = client
        .request(
            json!({ "id": 2, "method": "audio.configure", "params": { "asioBuffer": "lowest" } }),
        )
        .await;
    let settings = &reply["result"]["settings"];
    assert_eq!(settings["asioBuffer"], "lowest", "{reply}");
    assert_eq!(
        settings["enginePreset"], "auto",
        "a device choice, like the driver"
    );
    assert_eq!(reply["result"]["status"], "stopped");
    let reply = client
        .request(
            json!({ "id": 3, "method": "audio.configure", "params": { "asioBuffer": "tiny" } }),
        )
        .await;
    assert!(reply["error"].is_object(), "{reply}");
    server.stop().await;
}

#[tokio::test]
async fn the_monitor_tap_is_advertised_and_changes_without_touching_the_streams() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("audio.monitorTap.v1")),
        "{hello}"
    );
    for (id, tap) in [(2, "skipSlow"), (3, "micOnly"), (4, "fullChain")] {
        let reply = client
            .request(
                json!({ "id": id, "method": "audio.configure", "params": { "monitorTap": tap } }),
            )
            .await;
        assert_eq!(reply["result"]["settings"]["monitorTap"], tap, "{reply}");
        // Neither the preset nor anything else moved with it.
        assert_eq!(reply["result"]["settings"]["enginePreset"], "auto");
    }
    let reply = client
        .request(
            json!({ "id": 5, "method": "audio.configure", "params": { "monitorTap": "fastest" } }),
        )
        .await;
    assert!(reply["error"].is_object(), "{reply}");
    server.stop().await;
}

#[tokio::test]
async fn taking_apps_off_the_speakers_is_opt_in_and_says_what_it_needs() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("apps.output.v1")),
        "{hello}"
    );
    let reply = client
        .request(json!({ "id": 2, "method": "apps.list" }))
        .await;
    let output = &reply["result"]["output"];
    assert_eq!(output["enabled"], false, "{reply}");
    assert_eq!(output["moved"], json!([]));
    // This test engine has no child to run, so it says it can't, and moves nothing.
    assert_eq!(output["available"], false);
    assert!(output["error"].is_string());
    let reply = client
        .request(json!({ "id": 3, "method": "apps.setOutput", "params": { "enabled": true } }))
        .await;
    let output = &reply["result"]["output"];
    assert_eq!(output["enabled"], true, "{reply}");
    assert!(
        output["problem"].as_str().unwrap().contains("Choose"),
        "{reply}"
    );
    // Marking an app is kept with its route, which stays off until it is turned on.
    let reply = client
        .request(json!({ "id": 4, "method": "apps.set", "params": { "exe": "nothing-here.exe", "offSpeakers": true } }))
        .await;
    let app = reply["result"]["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["exe"] == "nothing-here.exe")
        .cloned()
        .expect("the route is listed");
    assert_eq!(app["offSpeakers"], true, "{reply}");
    assert_eq!(app["enabled"], false);
    assert_eq!(app["speakersOff"], false);
    let reply = client
        .request(json!({ "id": 5, "method": "apps.setOutput", "params": { "speakers": "off" } }))
        .await;
    assert!(reply["error"].is_object(), "{reply}");
    let reply = client
        .request(json!({ "id": 6, "method": "apps.setOutput", "params": { "enabled": false } }))
        .await;
    assert_eq!(reply["result"]["output"]["enabled"], false, "{reply}");
    server.stop().await;
}

#[tokio::test]
async fn input_channels_switch_without_reopening_the_input_and_are_saved() {
    let _devices = AUDIO_DEVICES.lock().await;
    let folder =
        std::env::temp_dir().join(format!("micchain-input-channels-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("settings.json");
    let _ = std::fs::remove_file(&path);
    let server = RunningServer::start_with(false, Some(path.clone()));
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("audio.inputChannels.v1")),
        "{hello}"
    );
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("chain.noiseSuppression.v1")),
        "{hello}"
    );
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("chain.voiceGate.v1")),
        "{hello}"
    );
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("audio.gainLock.v1")),
        "{hello}"
    );
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("chain.noiseSuppression.inline.v1")),
        "{hello}"
    );
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("chain.noiseSuppression.highQuality.v1")),
        "{hello}"
    );
    client
        .request(json!({ "id": 2, "method": "audio.configure", "params": { "muted": true } }))
        .await;
    let started = client
        .request(json!({ "id": 3, "method": "audio.start" }))
        .await;
    assert_eq!(started["result"]["settings"]["inputChannels"], "mono");
    if started["result"]["status"] != "running" {
        eprintln!("audio did not start, so only the settings are checked: {started}");
    }

    // Other apps can take the interface meanwhile; the stream is only
    // compared while it keeps running.
    let mut running = started["result"]["status"] == "running";
    let mut id = 4;
    for (params, mode, channel) in [
        (
            json!({ "inputChannels": "mono", "captureChannel": 1 }),
            "mono",
            json!(1),
        ),
        (json!({ "inputChannels": "mix" }), "mix", json!(1)),
        (json!({ "inputChannels": "stereo" }), "stereo", json!(1)),
        (
            json!({ "inputChannels": "mono", "captureChannel": 0 }),
            "mono",
            json!(0),
        ),
    ] {
        let reply = client
            .request(json!({ "id": id, "method": "audio.configure", "params": params }))
            .await;
        id += 1;
        let state = &reply["result"];
        assert_eq!(state["settings"]["inputChannels"], mode, "{reply}");
        assert_eq!(state["settings"]["captureChannel"], channel, "{reply}");
        running &= state["status"] == "running";
        if running {
            // Switched live, on the stream it had.
            assert_eq!(
                state["streams"]["capture"], started["result"]["streams"]["capture"],
                "{reply}"
            );
        }
    }
    let bad = client
        .request(
            json!({ "id": id, "method": "audio.configure", "params": { "inputChannels": "left" } }),
        )
        .await;
    assert_eq!(bad["error"]["code"], "invalid_params", "{bad}");
    client
        .request(json!({ "id": id + 1, "method": "audio.configure", "params": { "inputChannels": "mix" } }))
        .await;
    client
        .request(json!({ "id": id + 2, "method": "audio.stop" }))
        .await;
    server.stop().await;
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["audio"]["inputChannels"], "mix");
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn audio_configure_applies_partial_updates_and_rejects_bad_ones() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;

    let reply = client
        .request(json!({
            "id": 1,
            "method": "audio.configure",
            "params": { "gainDb": -12.0, "muted": true, "captureChannel": 0 }
        }))
        .await;
    assert_eq!(reply["result"]["settings"]["gainDb"], -12.0);
    assert_eq!(reply["result"]["settings"]["muted"], true);
    assert_eq!(reply["result"]["settings"]["captureChannel"], 0);

    // A null clears a nullable setting; fields that are absent stay as they were.
    let reply = client
        .request(json!({
            "id": 2,
            "method": "audio.configure",
            "params": { "captureChannel": null }
        }))
        .await;
    assert_eq!(reply["result"]["settings"]["captureChannel"], Value::Null);
    assert_eq!(reply["result"]["settings"]["gainDb"], -12.0);

    let out_of_range = client
        .request(json!({ "id": 3, "method": "audio.configure", "params": { "gainDb": 400 } }))
        .await;
    assert_eq!(out_of_range["error"]["code"], "invalid_params");

    let unknown_field = client
        .request(json!({ "id": 4, "method": "audio.configure", "params": { "volume": 1 } }))
        .await;
    assert_eq!(unknown_field["error"]["code"], "invalid_params");
    server.stop().await;
}

#[tokio::test]
async fn the_headphone_path_has_its_own_chain_and_explains_what_it_needs() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;

    let mic = client
        .request(json!({ "id": 9, "method": "analysis.open" }))
        .await;
    let phones = client
        .request(json!({ "id": 10, "method": "headphones.analysis" }))
        .await;
    assert!(phones["result"]["name"].is_string());
    assert_ne!(mic["result"]["name"], phones["result"]["name"]);

    let state = client
        .request(json!({ "id": 1, "method": "audio.getState" }))
        .await;
    assert_eq!(state["result"]["headphones"]["status"], "stopped");
    assert_eq!(state["result"]["settings"]["headphones"]["enabled"], false);

    // Without devices it is wanted but cannot run, and says why.
    let reply = client
        .request(json!({ "id": 2, "method": "headphones.configure", "params": { "enabled": true, "gainDb": -3 } }))
        .await;
    assert_eq!(reply["result"]["headphones"]["status"], "recovering");
    assert!(reply["result"]["headphones"]["error"].is_string());
    assert_eq!(reply["result"]["settings"]["headphones"]["gainDb"], -3.0);
    // The microphone path is untouched.
    assert_eq!(reply["result"]["status"], "stopped");

    let looped = client
        .request(json!({ "id": 3, "method": "headphones.configure", "params": { "sourceDeviceId": "same", "outputDeviceId": "same" } }))
        .await;
    let error = looped["result"]["headphones"]["error"].as_str().unwrap();
    assert!(error.contains("loop"), "{error}");

    let eq = json!({ "bypassed": false, "effects": [{ "kind": "equalizer", "frequencyHz": 3000, "gainDb": -4 }] });
    let reply = client
        .request(json!({ "id": 4, "method": "headphones.setChain", "params": eq }))
        .await;
    let chain = &reply["result"]["settings"]["headphones"]["chain"];
    assert_eq!(chain["effects"][0]["kind"], "equalizer");
    assert_eq!(chain["effects"][0]["gainDb"], -4.0);
    // The microphone chain is a different chain.
    assert_eq!(reply["result"]["settings"]["chain"]["effects"], json!([]));

    let plugin = json!({ "bypassed": false, "effects": [{ "kind": "plugin", "plugin": { "path": "C:/x.vst3", "classId": "00000000000000000000000000000000" } }] });
    let refused = client
        .request(json!({ "id": 5, "method": "headphones.setChain", "params": plugin }))
        .await;
    assert_eq!(refused["error"]["code"], "invalid_params");

    let unknown = client
        .request(json!({ "id": 6, "method": "headphones.configure", "params": { "volume": 1 } }))
        .await;
    assert_eq!(unknown["error"]["code"], "invalid_params");

    let reply = client
        .request(
            json!({ "id": 7, "method": "headphones.configure", "params": { "enabled": false } }),
        )
        .await;
    assert_eq!(reply["result"]["headphones"]["status"], "stopped");
    assert_eq!(reply["result"]["headphones"]["error"], Value::Null);
    server.stop().await;
}

#[tokio::test]
async fn channels_have_levels_mutes_meters_and_chains_of_their_own() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    let capabilities = hello["result"]["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("channels.v1")));

    let reply = client
        .request(json!({ "id": 2, "method": "channels.list" }))
        .await;
    let channels = reply["result"]["channels"].as_array().unwrap();
    let ids: Vec<&str> = channels.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["soundboard", "apps", "input2"]);
    assert_eq!(channels[0]["monitored"], true);
    assert_eq!(channels[1]["monitored"], false);
    assert_eq!(channels[2]["enabled"], false);
    assert_eq!(channels[2]["buffer"], "steady");

    let eq = json!({ "bypassed": false, "effects": [{ "kind": "equalizer", "frequencyHz": 3000, "gainDb": -4 }] });
    let reply = client
        .request(json!({ "id": 3, "method": "channels.set", "params": { "id": "apps", "level": 0.5, "muted": true, "chain": eq } }))
        .await;
    let apps = &reply["result"]["channels"][1];
    assert_eq!(apps["level"], 0.5);
    assert_eq!(apps["muted"], true);
    assert_eq!(apps["chain"]["effects"][0]["gainDb"], -4.0);

    for (id, params) in [
        (4, json!({ "id": "apps", "level": 9 })),
        (
            5,
            json!({ "id": "apps", "chain": { "bypassed": false, "effects": [{ "kind": "noiseSuppression" }] } }),
        ),
        (6, json!({ "id": "nope" })),
        (7, json!({ "id": "apps", "volume": 1 })),
    ] {
        let refused = client
            .request(json!({ "id": id, "method": "channels.set", "params": params }))
            .await;
        assert_eq!(refused["error"]["code"], "invalid_params", "{params}");
    }

    // A group of apps of its own; an app can only join a group that exists.
    let reply = client
        .request(json!({ "id": 8, "method": "channels.addGroup", "params": { "name": "Music" } }))
        .await;
    let group = reply["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(reply["result"]["channels"][2]["name"], "Music");
    let refused = client
        .request(json!({ "id": 9, "method": "apps.set", "params": { "exe": "nothing-here.exe", "group": "no-such-group" } }))
        .await;
    assert_eq!(refused["error"]["code"], "invalid_params");
    let levels = client
        .request(json!({ "id": 10, "method": "channels.levels" }))
        .await;
    assert!(levels["result"]["levels"][&group].is_number());
    let reply = client
        .request(json!({ "id": 11, "method": "channels.removeGroup", "params": { "id": group } }))
        .await;
    assert_eq!(reply["result"]["channels"].as_array().unwrap().len(), 3);

    // The second input says what it needs.
    let reply = client
        .request(json!({ "id": 12, "method": "channels.set", "params": { "id": "input2", "enabled": true, "buffer": "quick" } }))
        .await;
    let input = &reply["result"]["channels"][2];
    assert_eq!(input["enabled"], true);
    assert_eq!(input["bufferMs"], 15);
    assert!(input["error"].is_string());
    client
        .request(json!({ "id": 13, "method": "channels.set", "params": { "id": "input2", "enabled": false } }))
        .await;
    client
        .request(json!({ "id": 14, "method": "channels.set", "params": { "id": "apps", "level": 1, "muted": false, "chain": { "bypassed": false, "effects": [] } } }))
        .await;
    server.stop().await;
}

#[tokio::test]
async fn the_mic_and_each_channel_have_a_level_in_the_stream_and_the_monitor() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    let capabilities = hello["result"]["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("mixes.v1")));

    // The defaults are the routing yap had before the mixes.
    let reply = client
        .request(json!({ "id": 2, "method": "channels.list" }))
        .await;
    let result = &reply["result"];
    assert_eq!(result["mic"], json!({ "stream": 1.0, "monitor": 1.0 }));
    let channels = result["channels"].as_array().unwrap();
    let mixes: Vec<(f64, f64)> = channels
        .iter()
        .map(|c| {
            (
                c["stream"].as_f64().unwrap(),
                c["monitor"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(mixes, [(1.0, 1.0), (1.0, 0.0), (1.0, 1.0)]);

    // App audio in the monitor only; the voice out of the monitor.
    let reply = client
        .request(json!({ "id": 3, "method": "channels.set", "params": { "id": "apps", "stream": 0, "monitor": 0.5 } }))
        .await;
    let apps = &reply["result"]["channels"][1];
    assert_eq!(
        (apps["stream"].as_f64(), apps["monitor"].as_f64()),
        (Some(0.0), Some(0.5))
    );
    assert_eq!(apps["monitored"], true);
    let reply = client
        .request(
            json!({ "id": 4, "method": "channels.set", "params": { "id": "mic", "monitor": 0 } }),
        )
        .await;
    assert_eq!(
        reply["result"]["mic"],
        json!({ "stream": 1.0, "monitor": 0.0 })
    );

    for (id, params) in [
        (5, json!({ "id": "apps", "stream": 2 })),
        (6, json!({ "id": "mic", "level": 0.5 })),
        (7, json!({ "id": "mic", "monitor": -0.1 })),
    ] {
        let refused = client
            .request(json!({ "id": id, "method": "channels.set", "params": params }))
            .await;
        assert_eq!(refused["error"]["code"], "invalid_params", "{params}");
    }

    // Back to the defaults, for the other tests in this process.
    client
        .request(json!({ "id": 8, "method": "channels.set", "params": { "id": "apps", "stream": 1, "monitor": 0 } }))
        .await;
    client
        .request(json!({ "id": 9, "method": "channels.set", "params": { "id": "mic", "stream": 1, "monitor": 1 } }))
        .await;
    server.stop().await;
}

#[tokio::test]
async fn the_user_adds_mixes_with_levels_and_one_cable_each() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    let capabilities = hello["result"]["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("mixes.user.v1")));
    let reply = client
        .request(json!({ "id": 2, "method": "channels.list" }))
        .await;
    assert_eq!(reply["result"]["mixes"], json!([]));

    // A new mix carries the voice alone and plays nowhere yet.
    let reply = client
        .request(json!({ "id": 3, "method": "mixes.add", "params": { "name": "Recording" } }))
        .await;
    let id = reply["result"]["id"].as_str().unwrap().to_owned();
    let added = &reply["result"]["mixes"][0];
    assert_eq!(added["name"], "Recording");
    assert_eq!(added["mic"], 1.0);
    assert_eq!(added["levels"], json!({}));
    assert_eq!(added["outputs"], json!([]));

    let reply = client
        .request(json!({ "id": 4, "method": "mixes.set", "params": {
            "id": id, "mic": 0.5, "levels": { "soundboard": 1, "apps": 0.25 },
            "outputs": [{ "deviceId": "{0.0.0.00000000}.{cable-a}", "deviceName": "Cable A" }] } }))
        .await;
    let set = &reply["result"]["mixes"][0];
    assert_eq!(set["mic"], 0.5);
    assert_eq!(set["levels"], json!({ "apps": 0.25, "soundboard": 1.0 }));
    let output = &set["outputs"][0];
    assert_eq!(output["deviceName"], "Cable A");
    // Audio is stopped: the output does not play, and that is no error.
    assert_eq!(
        (output["running"].as_bool(), &output["error"]),
        (Some(false), &Value::Null)
    );

    // Apps taken off the speakers can't go to a mix's cable: the mix would hear them twice.
    let refused = client
        .request(json!({ "id": 14, "method": "apps.setOutput", "params": { "deviceId": "{0.0.0.00000000}.{CABLE-A}" } }))
        .await;
    assert_eq!(refused["error"]["code"], "invalid_params", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("your mixes"),
        "{refused}"
    );

    // A second mix may not use the same cable.
    let reply = client
        .request(json!({ "id": 5, "method": "mixes.add", "params": { "name": "Chat" } }))
        .await;
    let chat = reply["result"]["id"].as_str().unwrap().to_owned();
    for (n, params) in [
        (
            6,
            json!({ "id": chat, "outputs": [{ "deviceId": "{0.0.0.00000000}.{CABLE-A}" }] }),
        ),
        (7, json!({ "id": chat, "mic": 2 })),
        (8, json!({ "id": chat, "levels": { "nope": 1 } })),
        (9, json!({ "id": chat, "volume": 1 })),
        (10, json!({ "id": "mix-9", "mic": 1 })),
    ] {
        let refused = client
            .request(json!({ "id": n, "method": "mixes.set", "params": params }))
            .await;
        assert_eq!(refused["error"]["code"], "invalid_params", "{params}");
    }

    // Removed again, for the other tests in this process.
    for (n, mix) in [(11, id), (12, chat)] {
        let reply = client
            .request(json!({ "id": n, "method": "mixes.remove", "params": { "id": mix } }))
            .await;
        assert!(reply["result"]["mixes"].is_array());
    }
    let reply = client
        .request(json!({ "id": 13, "method": "mixes.remove", "params": { "id": "mix-1" } }))
        .await;
    assert_eq!(reply["error"]["code"], "invalid_params");
    server.stop().await;
}

/// Opens the machine's real default devices, muted so nothing is audible.
/// On a machine without audio devices the engine must report that instead.
#[tokio::test]
async fn audio_start_streams_or_explains_why_it_cannot() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "muted": true } }))
        .await;

    let started = client
        .request(json!({ "id": 2, "method": "audio.start" }))
        .await;

    let state = &started["result"];
    assert_eq!(state["settings"]["enabled"], true);
    match state["status"].as_str() {
        Some("running") => {
            assert_eq!(state["error"], Value::Null);
            assert!(state["streams"]["sampleRate"].as_u64().unwrap() > 0);
            assert!(state["streams"]["capture"]["deviceName"].is_string());

            // Audio is really flowing: counters advance between meter events.
            let descriptor = client
                .request(json!({"id": 20, "method": "meters.open"}))
                .await;
            let name = descriptor["result"]["name"].as_str().unwrap();
            let first = read_meters(name);
            let flowing = async {
                loop {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let meters = read_meters(name);
                    if meters["captureFrames"].as_u64() > first["captureFrames"].as_u64()
                        && meters["renderFrames"].as_u64() > Some(0)
                    {
                        break meters;
                    }
                }
            };
            let later = tokio::time::timeout(TIMEOUT, flowing)
                .await
                .unwrap_or_else(|_| panic!("audio never flowed: {first}"));
            assert!(later["latencyMs"].as_f64().unwrap() > 0.0);
            assert_eq!(later["outputPeak"], 0.0, "muted output must be silent");
        }
        Some("recovering") => {
            assert!(state["error"].is_string(), "a reason must be given");
            assert_eq!(state["streams"], Value::Null);
        }
        other => panic!("unexpected status {other:?}"),
    }

    let stopped = client
        .request(json!({ "id": 3, "method": "audio.stop" }))
        .await;
    assert_eq!(stopped["result"]["status"], "stopped");
    assert_eq!(stopped["result"]["error"], Value::Null);
    server.stop().await;
}

/// A mix plays on a second output while audio runs, and never on yap's main
/// one. Runs without ASIO, muted: yap's mute silences the mix as well. Skipped
/// on a machine without two outputs that open.
#[tokio::test]
async fn a_mix_plays_on_its_own_output_and_never_on_the_main_one() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": {
            "muted": true, "enginePreset": "custom", "asio": false
        } }))
        .await;
    let listed = client
        .request(json!({ "id": 2, "method": "devices.list" }))
        .await;
    let started = client
        .request(json!({ "id": 3, "method": "audio.start" }))
        .await;
    let main = started["result"]["streams"]["render"]["deviceId"].clone();
    let other = listed["result"]["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|device| {
            device["flow"] == "render" && device["id"] != main && !device["mixFormat"].is_null()
        })
        .cloned();
    if let (true, Some(other)) = (started["result"]["status"] == "running", other) {
        let reply = client
            .request(json!({ "id": 4, "method": "mixes.add", "params": { "name": "Recording" } }))
            .await;
        let mix = reply["result"]["id"].as_str().unwrap().to_owned();
        client
            .request(json!({ "id": 5, "method": "mixes.set", "params": {
                "id": mix, "outputs": [{ "deviceId": main }, { "deviceId": other["id"] }] } }))
            .await;
        let mut outputs = Value::Null;
        for attempt in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let list = client
                .request(json!({ "id": 10 + attempt, "method": "channels.list" }))
                .await;
            outputs = list["result"]["mixes"][0]["outputs"].clone();
            let settled = |output: &Value| {
                output["error"].is_string()
                    || (output["running"] == true && output["latencyMs"].is_number())
            };
            if outputs.as_array().unwrap().iter().all(settled) {
                break;
            }
        }
        eprintln!("mix outputs: {outputs}");
        assert_eq!(outputs[0]["running"], false, "{outputs}");
        assert!(
            outputs[0]["error"]
                .as_str()
                .is_some_and(|why| why.contains("main output")),
            "{outputs}"
        );
        // The second one plays, or says why Windows would not open it.
        assert!(
            outputs[1]["running"] == true || outputs[1]["error"].is_string(),
            "{outputs}"
        );
        // Removing the mix stops its outputs and leaves the stream running.
        let removed = client
            .request(json!({ "id": 200, "method": "mixes.remove", "params": { "id": mix } }))
            .await;
        assert_eq!(removed["result"]["mixes"], json!([]));
        tokio::time::sleep(Duration::from_millis(150)).await;
        let state = client
            .request(json!({ "id": 201, "method": "audio.getState" }))
            .await;
        assert_eq!(state["result"]["status"], "running", "{state}");
    }
    client
        .request(json!({ "id": 202, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

/// `audio.delay` takes the footer's delay apart. Without audio it says so;
/// with audio the parts add up to the path's delay. Runs without ASIO, muted.
#[tokio::test]
async fn the_delay_breakdown_adds_up_to_the_path_delay() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("audio.delay.v1")),
        "{hello}"
    );
    let stopped = client
        .request(json!({ "id": 2, "method": "audio.delay" }))
        .await;
    assert_eq!(stopped["error"]["code"], "invalid_params", "{stopped}");

    client
        .request(json!({ "id": 3, "method": "audio.configure", "params": {
            "muted": true, "enginePreset": "custom", "asio": false
        } }))
        .await;
    let started = client
        .request(json!({ "id": 4, "method": "audio.start" }))
        .await;
    if started["result"]["status"] == "running" {
        let mut delay = Value::Null;
        for attempt in 0..40 {
            delay = client
                .request(json!({ "id": 10 + attempt, "method": "audio.delay" }))
                .await["result"]
                .clone();
            if delay["pathMs"].as_f64().unwrap_or(0.0) > 0.0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let part = |name: &str| {
            delay[name]
                .as_f64()
                .unwrap_or_else(|| panic!("{name}: {delay}"))
        };
        assert!(part("pathMs") > 0.0, "{delay}");
        let parts = part("inputMs") + part("marginMs") + part("outputBufferMs") + part("outputMs");
        assert!((parts - part("pathMs")).abs() < 0.01, "{delay}");
        assert!((part("totalMs") - part("pathMs") - part("effectsMs")).abs() < 0.01);
        assert_eq!(delay["effects"], json!([]), "an empty chain adds nothing");
        assert_eq!(
            delay["sampleRate"], started["result"]["streams"]["sampleRate"],
            "{delay}"
        );
        assert!(delay["cable"].is_boolean() && delay["converted"].is_boolean());
    } else {
        eprintln!("no audio devices here; only the stopped answer was checked");
    }
    client
        .request(json!({ "id": 5, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

/// A saved input whose endpoint ID is gone is found again by its name, with
/// its channel; one whose name is gone too falls back to the default, and
/// the state says so.
#[tokio::test]
async fn a_saved_input_is_found_by_name_or_falls_back_with_a_notice() {
    let _devices = AUDIO_DEVICES.lock().await;
    let folder = std::env::temp_dir().join(format!("micchain-reconnect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("settings.json");

    // Learn a real input's name from a throwaway engine.
    let probe = RunningServer::start(false);
    let mut client = Client::connect(&probe.pipe_name).await;
    let listed = client
        .request(json!({ "id": 1, "method": "devices.list" }))
        .await;
    probe.stop().await;
    let devices = listed["result"]["devices"].as_array().unwrap().clone();
    let inputs: Vec<_> = devices.iter().filter(|d| d["flow"] == "capture").collect();
    let unique = inputs.iter().find(|d| {
        inputs
            .iter()
            .filter(|other| other["name"] == d["name"])
            .count()
            == 1
    });
    let Some(input) = unique else {
        eprintln!("skipped: no input with a unique name on this machine");
        return;
    };
    let (id, name) = (
        input["id"].as_str().unwrap(),
        input["name"].as_str().unwrap(),
    );

    // The interface came back under a new ID: the name finds it again.
    std::fs::write(
        &path,
        json!({ "version": 1, "audio": {
            "captureDeviceId": "{0.0.1.00000000}.{00000000-0000-0000-0000-00000000dead}",
            "captureDeviceName": name, "captureChannel": 0, "muted": true
        }})
        .to_string(),
    )
    .unwrap();
    let server = RunningServer::start_with(false, Some(path.clone()));
    let mut client = Client::connect(&server.pipe_name).await;
    let started = client
        .request(json!({ "id": 2, "method": "audio.start" }))
        .await;
    let state = &started["result"];
    assert_eq!(state["settings"]["captureDeviceId"], id, "{state}");
    assert_eq!(state["settings"]["captureDeviceName"], name);
    assert_eq!(state["settings"]["captureChannel"], 0);
    assert_eq!(state["deviceFallbacks"], json!([]));
    if state["status"] == "running" {
        assert_eq!(state["streams"]["capture"]["deviceId"], id);
    }
    client
        .request(json!({ "id": 3, "method": "audio.stop" }))
        .await;
    server.stop().await;
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["audio"]["captureDeviceId"], id, "the new ID is saved");

    // Neither the ID nor the name is there: yap waits for that microphone and
    // says so, and never records from another one.
    std::fs::write(
        &path,
        json!({ "version": 1, "audio": {
            "captureDeviceId": "{0.0.1.00000000}.{00000000-0000-0000-0000-00000000dead}",
            "captureDeviceName": "Not A Real Microphone (yap test)", "muted": true
        }})
        .to_string(),
    )
    .unwrap();
    let server = RunningServer::start_with(false, Some(path.clone()));
    let mut client = Client::connect(&server.pipe_name).await;
    let started = client
        .request(json!({ "id": 4, "method": "audio.start" }))
        .await;
    let state = &started["result"];
    let fallbacks = state["deviceFallbacks"].as_array().unwrap();
    assert_eq!(fallbacks.len(), 1, "{state}");
    assert_eq!(fallbacks[0]["role"], "capture");
    assert!(
        fallbacks[0]["message"]
            .as_str()
            .unwrap()
            .contains("Not A Real Microphone")
    );
    assert_eq!(
        state["settings"]["captureDeviceName"],
        "Not A Real Microphone (yap test)"
    );
    assert_eq!(state["status"], "recovering", "{state}");
    assert_eq!(state["streams"], Value::Null);
    assert_eq!(state["error"], fallbacks[0]["message"]);
    client
        .request(json!({ "id": 5, "method": "audio.stop" }))
        .await;
    server.stop().await;
    let _ = std::fs::remove_dir_all(&folder);
}

/// Only reads: setting a cable up would change this machine's devices.
#[tokio::test]
async fn cables_are_listed_and_only_a_cable_can_be_prepared() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    let capabilities = hello["result"]["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("cables.v1")), "{hello}");
    let listed = client
        .request(json!({ "id": 2, "method": "cables.list" }))
        .await;
    for cable in listed["result"]["cables"].as_array().expect("a list") {
        assert!(cable["playback"]["id"].is_string(), "{cable}");
        assert!(cable["problems"].is_array(), "{cable}");
    }
    let refused = client
        .request(
            json!({ "id": 3, "method": "cables.prepare", "params": { "playbackId": "{none}" } }),
        )
        .await;
    assert!(refused["error"]["message"].is_string(), "{refused}");
    server.stop().await;
}

#[tokio::test]
async fn diagnostics_describe_the_running_path_as_text() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "muted": true } }))
        .await;
    let started = client
        .request(json!({ "id": 2, "method": "audio.start" }))
        .await;
    let reply = client
        .request(json!({ "id": 3, "method": "diagnostics.report" }))
        .await;
    let text = reply["result"]["text"].as_str().expect("a text report");
    if std::env::var_os("YAP_PRINT_DIAGNOSTICS").is_some() {
        eprintln!("{text}");
    }
    assert!(text.starts_with("yap diagnostics"), "{text}");
    assert!(text.contains("No audio is included"));
    assert!(text.contains(
        "
Devices"
    ));
    if started["result"]["status"] == "running" {
        assert!(text.contains("Buffer plan"), "{text}");
        assert!(text.contains("Underruns"), "{text}");
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        assert!(!text.contains(&profile), "the profile folder is shortened");
    }
    client
        .request(json!({ "id": 4, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

/// The "Discord can hear you" check on the Steam cable, muted: the recording
/// side is opened and listened to, but silence is never judged, so nobody on
/// the other end hears anything and the counts stay at zero.
#[tokio::test]
async fn the_cable_check_listens_to_the_recording_side_without_judging_silence() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let refused = client
        .request(json!({ "id": 1, "method": "cable.check" }))
        .await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not running"),
        "{refused}"
    );
    let listed = client
        .request(json!({ "id": 2, "method": "devices.list" }))
        .await;
    let devices = listed["result"]["devices"].as_array().unwrap().clone();
    let named = |flow: &str, name: &str| {
        devices
            .iter()
            .find(|d| d["flow"] == flow && d["name"] == name)
            .map(|d| d["id"].as_str().unwrap().to_owned())
    };
    let (Some(speakers), Some(microphone)) = (
        named("render", "Speakers (Steam Streaming Microphone)"),
        named("capture", "Microphone (Steam Streaming Microphone)"),
    ) else {
        eprintln!("skipped: the Steam cable is not turned on");
        server.stop().await;
        return;
    };
    // Any input but the cable itself.
    let input = devices
        .iter()
        .find(|d| d["flow"] == "capture" && d["id"] != microphone.as_str())
        .map(|d| d["id"].clone());
    client
        .request(json!({ "id": 3, "method": "audio.configure", "params": {
            "muted": true, "renderDeviceId": speakers, "captureDeviceId": input
        } }))
        .await;
    let started = client
        .request(json!({ "id": 4, "method": "audio.start" }))
        .await;
    if started["result"]["status"] != "running" {
        eprintln!("skipped: audio did not start: {started}");
        server.stop().await;
        return;
    }
    let first = client
        .request(json!({ "id": 5, "method": "cable.check" }))
        .await;
    assert_eq!(first["result"]["checking"], true, "{first}");
    assert_eq!(first["result"]["recording"], microphone.as_str());
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let later = client
        .request(json!({ "id": 6, "method": "cable.check" }))
        .await;
    assert_eq!(later["result"]["checking"], true, "{later}");
    assert_eq!(later["result"]["heard"], 0, "muted output is never judged");
    assert_eq!(later["result"]["missed"], 0, "muted output is never judged");
    client
        .request(json!({ "id": 7, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

#[tokio::test]
async fn a_fresh_engine_has_no_plugin_records() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    let capabilities = hello["result"]["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("plugins.compat.v1")));
    let records = client
        .request(json!({ "id": 2, "method": "plugins.compatibility" }))
        .await;
    assert_eq!(records["result"], json!({ "plugins": [] }));
    server.stop().await;
}

#[tokio::test]
async fn state_changes_are_pushed_to_other_clients() {
    let server = RunningServer::start(false);
    let mut actor = Client::connect(&server.pipe_name).await;
    let mut observer = Client::connect(&server.pipe_name).await;
    // Make sure the observer is fully attached before the change happens.
    observer
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;

    actor
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "gainDb": -3.0 } }))
        .await;

    let pushed = observer.next_event("audio.state").await;
    assert_eq!(pushed["settings"]["gainDb"], -3.0);
    server.stop().await;
}

#[tokio::test]
async fn engine_shutdown_replies_before_the_engine_stops() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;

    let reply = client
        .request(json!({ "id": 9, "method": "engine.shutdown" }))
        .await;

    assert_eq!(reply["id"], 9);
    assert!(reply["result"].is_object());
    tokio::time::timeout(TIMEOUT, server.task)
        .await
        .expect("engine stops after the request")
        .expect("server task does not panic")
        .expect("engine exits cleanly");
}

#[tokio::test]
async fn an_idle_engine_stays_up_while_audio_is_enabled() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(true);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "muted": true } }))
        .await;
    client
        .request(json!({ "id": 2, "method": "audio.start" }))
        .await;

    // The last client leaves, but the microphone path is still wanted.
    drop(client);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!server.task.is_finished(), "engine must keep running");

    // Turning audio off with nobody connected leaves nothing to do.
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 3, "method": "audio.stop" }))
        .await;
    drop(client);
    tokio::time::timeout(TIMEOUT, server.task)
        .await
        .expect("engine exits once idle")
        .expect("server task does not panic")
        .expect("engine exits cleanly");
}

fn read_meters(name: &str) -> Value {
    use std::sync::atomic::AtomicU64;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
    };
    use windows::core::HSTRING;
    // SAFETY: a read-only view of the initialized meter block. Aligned payload
    // slots are AtomicU64, written by the controller.
    unsafe {
        let handle = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name)).unwrap();
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 112);
        assert!(!view.Value.is_null());
        let slots = view.Value.cast::<AtomicU64>();
        let values = loop {
            let before = (*slots.add(1)).load(Ordering::SeqCst);
            if before % 2 != 0 {
                continue;
            }
            let values: [u64; 12] =
                std::array::from_fn(|i| (*slots.add(i + 2)).load(Ordering::SeqCst));
            if before == (*slots.add(1)).load(Ordering::SeqCst) {
                break values;
            }
        };
        UnmapViewOfFile(view).unwrap();
        CloseHandle(handle).unwrap();
        json!({"captureFrames":values[0], "renderFrames":values[1],
            "outputPeak":f32::from_bits(values[8] as u32), "latencyMs":f32::from_bits(values[9] as u32)})
    }
}

/// The voice-aware gate option is kept with the chain and left out of a
/// plain gate, so chains saved before it read the same.
#[tokio::test]
async fn a_voice_aware_gate_is_kept_with_the_chain() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let chain = json!({
        "bypassed": false,
        "effects": [
            { "kind": "noiseSuppression" },
            { "kind": "gate", "thresholdDb": -40.0, "voiceAware": true },
            { "kind": "gate", "thresholdDb": -50.0 }
        ]
    });
    let set = client
        .request(json!({ "id": 1, "method": "chain.set", "params": chain }))
        .await;
    let effects = set["result"]["settings"]["chain"]["effects"]
        .as_array()
        .unwrap_or_else(|| panic!("{set}"));
    assert_eq!(effects[1]["voiceAware"], true, "{set}");
    assert!(effects[2].get("voiceAware").is_none(), "{set}");
}

/// A real plugin in the live chain, through the same requests the app sends.
/// Needs the locally built gain fixture (`YAP_VST3_FIXTURE`); skipped without it.
#[tokio::test]
async fn a_vst3_plugin_runs_in_the_live_chain_and_takes_parameter_edits() {
    let Ok(fixture) = std::env::var("YAP_VST3_FIXTURE") else {
        eprintln!("YAP_VST3_FIXTURE not set; skipping");
        return;
    };
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "muted": true } }))
        .await;
    let chain = json!({
        "bypassed": false,
        "effects": [
            { "kind": "gain", "gainDb": -3.0 },
            { "kind": "plugin", "plugin": {
                "path": fixture,
                "classId": "5222336E2254004AAA69301AF318797D",
                "name": "Gain", "vendor": "Vendor"
            } }
        ]
    });
    let set = client
        .request(json!({ "id": 2, "method": "chain.set", "params": chain }))
        .await;
    let state = &set["result"];
    let effects = state["settings"]["chain"]["effects"].as_array().unwrap();
    let id = effects[1]["plugin"]["id"]
        .as_str()
        .expect("the engine assigned an ID")
        .to_owned();
    assert!(
        effects[1]["plugin"].get("state").is_none(),
        "state stays in the engine"
    );
    assert_eq!(state["plugins"][0]["id"], id.as_str());
    assert_eq!(state["plugins"][0]["loaded"], true, "{state}");

    // Its first load is on record.
    let records = client
        .request(json!({ "id": 30, "method": "plugins.compatibility" }))
        .await;
    let record = &records["result"]["plugins"][0];
    assert_eq!(
        record["classId"], "5222336E2254004AAA69301AF318797D",
        "{records}"
    );
    assert_eq!(record["layout"], "stereo");
    assert!(record["loadMs"].as_u64().is_some());
    assert!(record["summary"].as_str().unwrap().starts_with("loaded in"));

    let started = client
        .request(json!({ "id": 3, "method": "audio.start" }))
        .await;
    if started["result"]["status"] != "running" {
        eprintln!("no audio devices here; plugin loading was still verified");
        server.stop().await;
        return;
    }
    assert_eq!(started["result"]["plugins"][0]["error"], Value::Null);
    // The fixture reports no latency; the field is always present.
    assert_eq!(started["result"]["pluginLatencySamples"], 0, "{started}");

    let parameters = client
        .request(json!({ "id": 4, "method": "plugins.parameters", "params": { "id": id } }))
        .await;
    let list = parameters["result"]["parameters"]
        .as_array()
        .expect("parameters");
    assert!(!list.is_empty());
    let edited = client
        .request(json!({
            "id": 5,
            "method": "plugins.setParameter",
            "params": { "id": id, "paramId": 0, "value": 0.5 }
        }))
        .await;
    assert!(edited["result"]["text"].is_string(), "{edited}");
    let unknown = client
        .request(json!({ "id": 6, "method": "plugins.parameters", "params": { "id": "nope" } }))
        .await;
    assert_eq!(unknown["error"]["code"], "plugin_error");

    // Re-sending the chain (as the app does for any edit) keeps the instance.
    let mut resent = set["result"]["settings"]["chain"].clone();
    resent["effects"][0]["gainDb"] = json!(-6.0);
    let again = client
        .request(json!({ "id": 7, "method": "chain.set", "params": resent }))
        .await;
    assert_eq!(
        again["result"]["settings"]["chain"]["effects"][1]["plugin"]["id"],
        id.as_str()
    );
    let still = client
        .request(json!({ "id": 8, "method": "plugins.parameters", "params": { "id": id } }))
        .await;
    assert_eq!(
        still["result"]["parameters"][0]["value"], 0.5,
        "same instance, same value"
    );

    // Removing it releases the instance while audio keeps running.
    let removed = client
        .request(json!({
            "id": 9,
            "method": "chain.set",
            "params": { "bypassed": false, "effects": [{ "kind": "gain" }] }
        }))
        .await;
    assert_eq!(removed["result"]["status"], "running");
    assert_eq!(removed["result"]["plugins"], json!([]));
    // The instance is released once the audio thread hands its node back.
    let mut released = false;
    for attempt in 0..40 {
        let gone = client
            .request(json!({ "id": 100 + attempt, "method": "plugins.parameters", "params": { "id": id } }))
            .await;
        if gone["error"]["code"] == "plugin_error" {
            released = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(released, "the removed plugin instance was released");
    client
        .request(json!({ "id": 11, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

/// Plugins report latency only once processing is set up, so the state must
/// carry the value from after the node was prepared, both when audio starts
/// with the plugin and when the plugin is added to running audio.
/// Needs `YAP_VST3_LATENT=PATH|CLASSID` of a plugin that reports latency
/// (soothe2 does); skipped without it or without audio devices.
#[tokio::test]
async fn a_latent_plugin_reports_its_latency_once_audio_runs() {
    let Ok(spec) = std::env::var("YAP_VST3_LATENT") else {
        eprintln!("YAP_VST3_LATENT not set; skipping");
        return;
    };
    let (path, class) = spec.split_once('|').expect("PATH|CLASSID");
    let _devices = AUDIO_DEVICES.lock().await;
    let plugin = json!({ "kind": "plugin", "plugin": {
        "path": path, "classId": class, "name": "Latent", "vendor": "Vendor"
    } });
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "muted": true } }))
        .await;
    client
        .request(json!({ "id": 2, "method": "chain.set", "params": { "bypassed": false, "effects": [plugin.clone()] } }))
        .await;
    let started = client
        .request(json!({ "id": 3, "method": "audio.start" }))
        .await;
    if started["result"]["status"] != "running" {
        eprintln!("no audio devices here; skipping");
        server.stop().await;
        return;
    }
    let at_start = started["result"]["pluginLatencySamples"].as_u64().unwrap();
    assert!(at_start > 0, "{started}");
    assert_eq!(started["result"]["plugins"][0]["latencySamples"], at_start);

    // Added to a running path: a second instance after a built-in effect.
    let added = client
        .request(json!({
            "id": 4,
            "method": "chain.set",
            "params": {
                "bypassed": false,
                "effects": [started["result"]["settings"]["chain"]["effects"][0].clone(), { "kind": "gain" }, plugin]
            }
        }))
        .await;
    let plugins = added["result"]["plugins"].as_array().expect("plugins");
    assert_eq!(plugins.len(), 2, "{added}");
    assert!(
        plugins[1]["latencySamples"].as_u64().unwrap() > 0,
        "{added}"
    );
    assert_eq!(
        added["result"]["pluginLatencySamples"].as_u64().unwrap(),
        plugins
            .iter()
            .map(|p| p["latencySamples"].as_u64().unwrap())
            .sum::<u64>()
    );
    client
        .request(json!({ "id": 5, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

/// The sound check needs running audio; without it the engine says so, and
/// opens no device to find out.
#[tokio::test]
async fn sound_check_needs_running_audio() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("soundCheck.v1")),
        "{hello}"
    );

    let state = client
        .request(json!({ "id": 2, "method": "soundCheck.state" }))
        .await;
    assert_eq!(state["result"]["phase"], "idle", "{state}");
    assert_eq!(state["result"]["error"], Value::Null);

    let start = client
        .request(json!({ "id": 3, "method": "soundCheck.start", "params": { "seconds": 10 } }))
        .await;
    assert_eq!(start["error"]["code"], "invalid_params", "{start}");
    assert!(
        start["error"]["message"]
            .as_str()
            .unwrap()
            .contains("start audio"),
        "{start}"
    );

    let bad = client
        .request(json!({ "id": 4, "method": "soundCheck.start", "params": { "seconds": -1 } }))
        .await;
    assert_eq!(bad["error"]["code"], "invalid_params", "{bad}");

    let stop = client
        .request(json!({ "id": 5, "method": "soundCheck.stop" }))
        .await;
    assert_eq!(stop["result"]["phase"], "idle", "{stop}");
    server.stop().await;
}

/// "Tune my voice" without a microphone: recording is refused, a file the
/// user chose gets a suggestion, no reply holds sound, and nothing is left once it is forgotten.
#[tokio::test]
async fn a_voice_is_tuned_from_a_file_without_opening_a_device() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let refused = client
        .request(json!({ "id": 1, "method": "voice.record" }))
        .await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("start audio"),
        "{refused}"
    );
    let goal = json!({ "goal": "warmVoice", "strength": "subtle" });
    let early = client
        .request(json!({ "id": 2, "method": "voice.suggest", "params": goal }))
        .await;
    assert_eq!(early["error"]["code"], "invalid_params", "{early}");
    let odd = client
        .request(json!({ "id": 3, "method": "voice.suggest", "params": { "goal": "loud" } }))
        .await;
    assert_eq!(odd["error"]["code"], "invalid_params", "{odd}");

    let file = std::env::temp_dir().join(format!("yap-voice-{}.wav", std::process::id()));
    let voice = yap_voice::synth::voice(48_000, 5.0, &Default::default());
    std::fs::write(&file, yap_voice::render::wav(&voice)).unwrap();
    let opened = client
        .request(json!({ "id": 4, "method": "voice.open", "params": { "path": file } }))
        .await;
    std::fs::remove_file(&file).unwrap();
    assert_eq!(opened["result"]["phase"], "ready", "{opened}");

    let started = client
        .request(json!({ "id": 5, "method": "voice.suggest", "params": goal }))
        .await;
    assert_eq!(started["result"]["phase"], "working", "{started}");
    let mut state = Value::Null;
    for _ in 0..600 {
        state = client
            .request(json!({ "id": 6, "method": "voice.state" }))
            .await["result"]
            .take();
        if state["phase"] != "working" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(state["phase"], "tuned", "{state}");
    assert_eq!(state["report"]["goal"], "warmVoice");
    assert!(state.to_string().len() < 40_000, "numbers only");

    let silent = client
        .request(json!({ "id": 7, "method": "voice.play", "params": { "tuned": true } }))
        .await;
    assert_eq!(silent["error"]["code"], "invalid_params", "{silent}");
    let gone = client
        .request(json!({ "id": 8, "method": "voice.forget" }))
        .await;
    assert_eq!(gone["result"]["phase"], "empty", "{gone}");
    assert_eq!(gone["result"]["report"], Value::Null);
    server.stop().await;
}

/// The same work in the process the engine starts for it, which ends when
/// nobody wants the result any more.
#[test]
fn the_voice_worker_answers_and_can_be_stopped() {
    use micchain_engine::voice_work::{Job, run};
    use std::sync::atomic::AtomicBool;
    let engine = std::path::Path::new(env!("CARGO_BIN_EXE_yap-engine"));
    let job = |seconds| Job {
        rate: 48_000,
        goal: yap_voice::advise::Goal::ClearSpeech,
        strength: yap_voice::advise::Strength::Balanced,
        chain: Default::default(),
        mono: yap_voice::synth::voice(48_000, seconds, &Default::default()).mono(),
    };
    let done = run(engine, &job(4.0), &AtomicBool::new(false))
        .ok()
        .unwrap();
    assert_eq!(done.before.len(), 48_000 * 4 * 2);
    assert_eq!(done.after.len(), done.before.len());
    assert!(done.report["chain"]["effects"].is_array());

    let start = std::time::Instant::now();
    assert!(run(engine, &job(20.0), &AtomicBool::new(true)).is_err());
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

/// "Talk for 5 seconds": refused while audio is stopped, then listens for
/// five seconds and reports a finished reading. Muted, and never through
/// ASIO, so a live interface is left alone.
#[tokio::test]
async fn the_level_check_listens_for_five_seconds_while_audio_runs() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let hello = client
        .request(json!({ "id": 1, "method": "engine.hello" }))
        .await;
    assert!(
        hello["result"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("level.check.v1")),
        "{hello}"
    );
    let idle = client
        .request(json!({ "id": 2, "method": "level.check" }))
        .await;
    assert_eq!(idle["result"]["measuring"], false, "{idle}");
    assert_eq!(idle["result"]["speechPeakDb"], Value::Null);
    let refused = client
        .request(json!({ "id": 3, "method": "level.check", "params": { "start": true } }))
        .await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not running"),
        "{refused}"
    );
    // A refused start leaves no check running and no error behind.
    let still_idle = client
        .request(json!({ "id": 31, "method": "level.check" }))
        .await;
    assert_eq!(still_idle["result"]["measuring"], false, "{still_idle}");
    assert!(still_idle["result"]["error"].is_null(), "{still_idle}");
    client
        .request(json!({ "id": 4, "method": "audio.configure", "params": {
            "muted": true, "asio": false, "enginePreset": "custom"
        } }))
        .await;
    let started = client
        .request(json!({ "id": 5, "method": "audio.start" }))
        .await;
    if started["result"]["status"] != "running" {
        eprintln!("skipped: audio did not start: {started}");
        server.stop().await;
        return;
    }
    let first = client
        .request(json!({ "id": 6, "method": "level.check", "params": { "start": true } }))
        .await;
    assert_eq!(first["result"]["measuring"], true, "{first}");
    assert!(first["result"]["progress"].as_f64().unwrap() < 0.5);
    tokio::time::sleep(Duration::from_millis(5_600)).await;
    let done = client
        .request(json!({ "id": 7, "method": "level.check" }))
        .await;
    assert_eq!(done["result"]["measuring"], false, "{done}");
    assert_eq!(done["result"]["progress"], 1.0, "{done}");
    assert!(done["result"]["floorDb"].is_number(), "{done}");
    // Stopping audio part way through ends the check and says why.
    let again = client
        .request(json!({ "id": 8, "method": "level.check", "params": { "start": true } }))
        .await;
    assert_eq!(again["result"]["measuring"], true, "{again}");
    client
        .request(json!({ "id": 9, "method": "audio.stop" }))
        .await;
    let ended = client
        .request(json!({ "id": 10, "method": "level.check" }))
        .await;
    assert_eq!(ended["result"]["measuring"], false, "{ended}");
    assert!(
        ended["result"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("stopped"),
        "{ended}"
    );
    server.stop().await;
}

/// Inline noise suppression holds the voice back about 20 ms, and high
/// quality mode about 55 ms; the state reports that delay at the running
/// rate, and nothing without either. Skipped without audio devices. Never
/// uses ASIO.
#[tokio::test]
async fn inline_noise_suppression_reports_its_delay() {
    let _devices = AUDIO_DEVICES.lock().await;
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    client
        .request(json!({ "id": 1, "method": "audio.configure", "params": { "muted": true, "asio": false, "enginePreset": "custom" } }))
        .await;
    client
        .request(json!({ "id": 2, "method": "chain.set", "params": { "bypassed": false, "effects": [{ "kind": "noiseSuppression" }] } }))
        .await;
    let started = client
        .request(json!({ "id": 3, "method": "audio.start" }))
        .await;
    if started["result"]["status"] != "running" {
        eprintln!("no audio devices here; skipping");
        server.stop().await;
        return;
    }
    assert_eq!(started["result"]["effectLatencySamples"], 0, "{started}");
    let rate = started["result"]["streams"]["sampleRate"].as_u64().unwrap();

    let inline = client
        .request(json!({ "id": 4, "method": "chain.set", "params": { "bypassed": false, "effects": [{ "kind": "noiseSuppression", "inline": true }] } }))
        .await;
    assert_eq!(
        inline["result"]["settings"]["chain"]["effects"][0]["inline"], true,
        "{inline}"
    );
    let samples = inline["result"]["effectLatencySamples"].as_u64().unwrap();
    let ms = samples as f64 * 1000.0 / rate as f64;
    assert!((20.0..21.0).contains(&ms), "{ms:.2} ms at {rate} Hz");
    // The footer's delay list names it with the same figure.
    let delay = client
        .request(json!({ "id": 5, "method": "audio.delay" }))
        .await;
    let effect = &delay["result"]["effects"][0];
    assert_eq!(effect["kind"], "noiseSuppression", "{delay}");
    assert!(
        (effect["ms"].as_f64().unwrap() - ms).abs() < 0.01,
        "{delay}"
    );

    // High quality wins over inline, and is saved alongside it.
    let high = client
        .request(json!({ "id": 6, "method": "chain.set", "params": { "bypassed": false, "effects": [{ "kind": "noiseSuppression", "inline": true, "highQuality": true }] } }))
        .await;
    assert_eq!(
        high["result"]["settings"]["chain"]["effects"][0]["highQuality"], true,
        "{high}"
    );
    let samples = high["result"]["effectLatencySamples"].as_u64().unwrap();
    let ms = samples as f64 * 1000.0 / rate as f64;
    assert!((54.9..55.1).contains(&ms), "{ms:.2} ms at {rate} Hz");
    let delay = client
        .request(json!({ "id": 7, "method": "audio.delay" }))
        .await;
    assert!(
        (delay["result"]["effects"][0]["ms"].as_f64().unwrap() - ms).abs() < 0.01,
        "{delay}"
    );
    client
        .request(json!({ "id": 8, "method": "audio.stop" }))
        .await;
    server.stop().await;
}

#[tokio::test]
async fn one_mixer_channel_at_a_time_can_be_listened_to() {
    let server = RunningServer::start(false);
    let mut client = Client::connect(&server.pipe_name).await;
    let opened = client
        .request(json!({"id":1,"method":"channels.analysis"}))
        .await;
    assert!(opened["result"]["name"].is_string(), "{opened}");
    for (id, channel) in [
        (2, json!("apps")),
        (3, json!("soundboard")),
        (4, json!(null)),
    ] {
        let reply = client
            .request(json!({"id":id,"method":"channels.listen","params":{"id":channel}}))
            .await;
        assert!(reply["error"].is_null(), "{reply}");
    }
    let reply = client
        .request(json!({"id":5,"method":"channels.listen","params":{"id":"nowhere"}}))
        .await;
    assert_eq!(reply["error"]["code"], "invalid_params");
    server.stop().await;
}
