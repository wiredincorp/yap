//! The real `yap-mcp` against a real `yap-engine`, each a process of its own,
//! as an MCP client would have them. The engine has its own pipe and keeps
//! its settings in memory, and no test starts audio: the yap that may be
//! running on this PC is never reached. Voices are made up.
//!
//! What stands in for something real here: the user's answers (a permission
//! file in a temporary folder, or `Says`), and the plugin, which is yap's own
//! test plugin `engine/vst3-crash-fixture`.

mod common;

use common::web::*;
use common::*;
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::model::ServerNotification;
use rmcp::model::{ReadResourceRequestParams, SubscriptionFilter};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt};
use rmcp::transport::TokioChildProcess;
use serde_json::{Value, json};
use yap_mcp::permission::Answer;
use yap_mcp::plugins::Plugins;
use yap_mcp::server::{Setup, YapServer};
use yap_mcp::store::Store;
use yap_voice::{render, synth};

#[tokio::test(flavor = "multi_thread")]
async fn both_kinds_of_client_can_look_at_yap() {
    let rig = Rig::start(json!({})).await;
    for lifecycle in [modern(), ClientLifecycleMode::Initialize] {
        let client = rig.client(lifecycle).await;
        let tools = names(&client).await;
        assert!(tools.contains(&"apply_chain".into()));
        assert!(
            !tools.contains(&"set_devices".into()),
            "what can be heard by others is off at first"
        );
        let status = call(&client, "get_status", json!({})).await;
        assert_eq!(status["yap"]["running"], json!(true));
        assert!(
            status["permissions"]["switchedOff"]
                .as_array()
                .unwrap()
                .contains(&json!("unmute_microphone"))
        );
        assert!(
            refused(&client, "unmute_microphone", json!({}))
                .await
                .contains("is off")
        );
        let chain = call(&client, "get_chain", json!({})).await;
        assert_eq!(chain["revision"].as_str().unwrap().len(), 12);
        // Every one of these goes to the engine and back.
        for tool in [
            "list_effects",
            "list_plugins",
            "list_recordings",
            "list_devices",
            "get_audio_settings",
            "list_presets",
            "get_mixer",
            "list_apps",
            "get_diagnostics",
            "get_history",
            "list_jobs",
        ] {
            let out = call(&client, tool, json!({})).await.to_string();
            let home = std::env::var("USERPROFILE").unwrap().replace('\\', "\\\\");
            assert!(!out.contains(&home), "{tool} shows the user's folders");
        }
        let resources = client.list_all_resources().await.unwrap();
        assert_eq!(resources.len(), 2);
        let read = client
            .read_resource(ReadResourceRequestParams::new("yap://chain"))
            .await
            .unwrap();
        assert_eq!(read.contents.len(), 1);
        client.cancel().await.unwrap();
    }
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_messages_come_out_and_it_ends_with_its_client() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let rig = Rig::start(json!({})).await;
    let mut child = rig
        .command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "by-hand", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {} });
    for message in [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": { "_meta": meta } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "_meta": meta, "name": "get_chain", "arguments": { "path": "C:\\" } } }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "_meta": meta, "name": "get_chain", "arguments": {} } }),
    ] {
        input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        let line = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let answer: Value = serde_json::from_str(&line).expect("a line is a message");
        assert_eq!(answer["id"], message["id"]);
        match message["id"].as_u64() {
            Some(2) => assert!(line.contains("unknown field"), "{line}"),
            _ => assert!(answer.get("result").is_some(), "{line}"),
        }
    }
    drop(input);
    let ended = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(ended.success());
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chain_goes_from_a_recording_to_yap_and_back() {
    let rig = Rig::start(json!({ "edit": "allow" })).await;
    let before = rig.chain().await;
    let client = rig.client(modern()).await;

    // The user gives it a recording by hand, never the agent by its path.
    let wav = rig.folder.path().join("my voice.wav");
    let voice = synth::voice(
        48_000,
        8.0,
        &synth::Voice {
            s_db: 2.0,
            ..Default::default()
        },
    );
    std::fs::write(&wav, render::wav(&voice)).unwrap();
    let added = rig
        .command()
        .arg("add-recording")
        .arg(&wav)
        .output()
        .await
        .unwrap();
    assert!(added.status.success());
    let list = call(&client, "list_recordings", json!({})).await;
    let recording = list["recordings"][0]["id"].clone();
    assert_eq!(list["recordings"][0]["name"], json!("my voice.wav"));
    assert!(
        refused(&client, "analyze_recording", json!({ "recordingId": wav }))
            .await
            .contains("never by a path")
    );

    let measured = raw(
        &client,
        "analyze_recording",
        json!({ "recordingId": recording, "spectrogram": true }),
    )
    .await;
    assert!(
        measured
            .content
            .iter()
            .any(|c| c.as_image().is_some_and(|i| i.mime_type == "image/png"))
    );
    let pitch = measured.structured_content.unwrap()["pitch"].clone();
    assert!(pitch.to_string().contains("medianHz"), "{pitch}");

    let proposal = call(
        &client,
        "suggest_chain",
        json!({ "recordingId": recording, "goal": "polishedRap" }),
    )
    .await;
    let id = proposal["proposalId"].clone();
    assert_eq!(
        proposal["installedAlternatives"]["compressor"][0]["name"],
        json!("Test plugin")
    );
    assert!(
        refused(&client, "apply_chain", json!({ "proposalId": id }))
            .await
            .contains("preview")
    );
    let preview = call(
        &client,
        "preview_chain",
        json!({ "proposalId": id, "recordingId": recording, "seconds": 5 }),
    )
    .await;
    assert_eq!(preview["canBeApplied"], json!(true), "{preview}");
    assert_eq!(rig.chain().await, before, "nothing changed so far");

    let applied = call(&client, "apply_chain", json!({ "proposalId": id })).await;
    let now = call(&client, "get_chain", json!({})).await;
    assert_eq!(now["revision"], applied["revision"]);
    assert_eq!(
        now["effects"], proposal["chain"]["effects"],
        "yap has just what was proposed"
    );
    assert!(
        call(&client, "list_presets", json!({}))
            .await
            .to_string()
            .contains("Before last AI change")
    );

    // The proposal was for the chain of before.
    assert!(
        refused(&client, "apply_chain", json!({ "proposalId": id }))
            .await
            .contains("was changed")
    );
    call(&client, "undo", json!({})).await;
    assert_eq!(rig.chain().await, before);
    assert!(
        refused(&client, "undo", json!({}))
            .await
            .contains("nothing to undo")
    );
    let history = call(&client, "get_history", json!({})).await;
    assert_eq!(history["history"][0]["tool"], json!("undo"));
    assert_eq!(history["history"][0]["client"], json!("yap-mcp-test"));
    client.cancel().await.unwrap();
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_wrong_changes_nothing() {
    let rig = Rig::start(json!({ "edit": "allow" })).await;
    let client = rig.client(modern()).await;
    let before = rig.chain().await;
    let revision = call(&client, "get_chain", json!({})).await["revision"].clone();
    let propose = |effects: Value, revision: &Value| json!({ "effects": effects, "note": "x", "baseRevision": revision });

    let error = refused(
        &client,
        "propose_chain",
        propose(
            json!([{ "effect": "gain", "settings": { "gainDb": 90 } }]),
            &revision,
        ),
    )
    .await;
    assert!(error.contains("between -60 and 24"), "{error}");
    let error = refused(
        &client,
        "propose_chain",
        propose(json!([{ "effect": "gain" }]), &json!("000000000000")),
    )
    .await;
    assert!(error.contains("is at revision"), "{error}");
    let error = refused(
        &client,
        "propose_chain",
        propose(
            json!([{ "plugin": "ffffffffffffffffffffffffffffffff" }]),
            &revision,
        ),
    )
    .await;
    assert!(error.contains("isn't installed"), "{error}");
    let error = refused(&client, "set_input_gain", json!({ "gainDb": 30 })).await;
    assert!(error.contains("-60 to 12"), "{error}");

    // Someone turns a knob in yap between proposal and apply.
    let proposal = call(
        &client,
        "propose_chain",
        propose(
            json!([{ "effect": "highPass" }, { "effect": "limiter" }]),
            &revision,
        ),
    )
    .await;
    let id = proposal["proposalId"].clone();
    call(
        &client,
        "preview_chain",
        json!({ "proposalId": id, "recordingId": "demo", "seconds": 3 }),
    )
    .await;
    let mut chain = before.clone();
    chain["bypassed"] = json!(true);
    rig.direct().call("chain.set", chain.clone()).await.unwrap();
    assert!(
        refused(&client, "apply_chain", json!({ "proposalId": id }))
            .await
            .contains("was changed")
    );
    assert_eq!(rig.chain().await, chain);

    // Much too loud, though a limiter ends it.
    let revision = call(&client, "get_chain", json!({})).await["revision"].clone();
    let proposal = call(
        &client,
        "propose_chain",
        propose(
            json!([
                { "effect": "gain", "settings": { "gainDb": 24 } },
                { "effect": "limiter", "settings": { "ceilingDb": 0, "gainDb": 24 } },
            ]),
            &revision,
        ),
    )
    .await;
    let id = proposal["proposalId"].clone();
    let preview = call(
        &client,
        "preview_chain",
        json!({ "proposalId": id, "recordingId": "demo", "seconds": 3 }),
    )
    .await;
    assert_eq!(preview["canBeApplied"], json!(false), "{preview}");
    assert!(
        refused(&client, "apply_chain", json!({ "proposalId": id }))
            .await
            .contains("can't be applied")
    );
    assert_eq!(rig.chain().await, chain);

    // The user stops everything, while the client is connected.
    assert!(
        rig.command()
            .arg("pause")
            .output()
            .await
            .unwrap()
            .status
            .success()
    );
    assert!(
        refused(&client, "get_chain", json!({}))
            .await
            .contains("paused")
    );
    assert_eq!(names(&client).await, ["get_status"]);
    std::fs::write(rig.folder.path().join("mcp.json"), "{ not json").unwrap();
    assert!(
        refused(&client, "get_chain", json!({}))
            .await
            .contains("nothing is allowed")
    );
    client.cancel().await.unwrap();
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_is_set_undone_previewed_and_may_crash() {
    let rig = Rig::start(json!({ "edit": "allow" })).await;
    let client = rig.client(modern()).await;
    let before = rig.chain().await;
    let known = call(
        &client,
        "get_plugin_parameters",
        json!({ "pluginId": FIXTURE_CLASS }),
    )
    .await;
    assert_eq!(known["parameters"][0]["title"], json!("Gain"));
    let revision = call(&client, "get_chain", json!({})).await["revision"].clone();
    let with = |parameters: Value| {
        json!({ "baseRevision": revision, "note": "a plugin",
        "effects": [{ "plugin": FIXTURE_CLASS, "parameters": parameters }] })
    };

    // An ID with another's title is a mix-up.
    let error = refused(
        &client,
        "propose_chain",
        with(json!([{ "id": 0, "title": "Mix", "value": 0.5 }])),
    )
    .await;
    assert!(error.contains("is called"), "{error}");

    // It crashes in the preview: that process ends, yap and yap-mcp don't.
    let bad = call(
        &client,
        "propose_chain",
        with(json!([{ "id": 1, "title": "Crash", "value": 1.0 / 3.0 }])),
    )
    .await;
    let error = refused(
        &client,
        "preview_chain",
        json!({ "proposalId": bad["proposalId"], "recordingId": "demo", "seconds": 3 }),
    )
    .await;
    assert!(error.contains("crashed while previewing"), "{error}");
    let error = refused(
        &client,
        "apply_chain",
        json!({ "proposalId": bad["proposalId"] }),
    )
    .await;
    assert!(error.contains("preview"), "{error}");
    assert_eq!(rig.chain().await, before);

    let good = call(
        &client,
        "propose_chain",
        with(json!([{ "id": 0, "title": "Gain", "value": 0.5 }])),
    )
    .await;
    let preview = call(
        &client,
        "preview_chain",
        json!({ "proposalId": good["proposalId"], "recordingId": "demo", "seconds": 3 }),
    )
    .await;
    let change =
        preview["after"]["lufs"].as_f64().unwrap() - preview["before"]["lufs"].as_f64().unwrap();
    assert!(
        (change + 6.0).abs() < 0.3,
        "half the gain is 6 dB less: {preview}"
    );
    call(
        &client,
        "apply_chain",
        json!({ "proposalId": good["proposalId"] }),
    )
    .await;

    let chain = call(&client, "get_chain", json!({})).await;
    let instance = chain["effects"][0]["plugin"]["instanceId"].clone();
    let gain = || async {
        let known = rig
            .direct()
            .call("plugins.parameters", json!({ "id": instance }))
            .await
            .unwrap();
        known["parameters"][0]["value"].as_f64().unwrap()
    };
    assert!((gain().await - 0.5).abs() < 1e-6, "the live one has it");
    call(
        &client,
        "set_plugin_parameter",
        json!({ "instanceId": instance,
        "parameter": { "id": 0, "title": "Gain", "value": 0.25 } }),
    )
    .await;
    assert!((gain().await - 0.25).abs() < 1e-6);
    call(&client, "undo", json!({})).await;
    assert!((gain().await - 0.5).abs() < 1e-6);
    call(&client, "undo", json!({})).await;
    assert_eq!(rig.chain().await, before);
    client.cancel().await.unwrap();
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_user_is_asked_and_their_no_counts() {
    let rig = Rig::start(json!({ "sensitive": "allow" })).await;
    let before = rig.chain().await;
    let no = Says::new(Answer::No);
    let client = rig.in_process(Arc::clone(&no)).await;
    let proposal = call(
        &client,
        "suggest_chain",
        json!({ "recordingId": "demo", "goal": "clearSpeech" }),
    )
    .await;
    let id = proposal["proposalId"].clone();
    call(
        &client,
        "preview_chain",
        json!({ "proposalId": id, "recordingId": "demo", "seconds": 3 }),
    )
    .await;
    refused(&client, "apply_chain", json!({ "proposalId": id })).await;
    assert_eq!(rig.chain().await, before);
    // Even "allow" is only "ask" for what others can hear.
    refused(&client, "unmute_microphone", json!({})).await;
    refused(&client, "delete_preset", json!({ "name": "x" })).await;
    {
        let asked = no.1.lock().unwrap();
        assert_eq!(asked.len(), 3);
        assert_eq!(asked[0].client, "yap-mcp-test");
        assert!(
            asked[0].details[0].starts_with("Adds: "),
            "{:?}",
            asked[0].details
        );
    }
    let history = call(&client, "get_history", json!({})).await;
    assert!(history["history"][0]["refused"].is_string(), "{history}");

    let yes = Says::new(Answer::Once);
    let client = rig.in_process(Arc::clone(&yes)).await;
    let id = call(
        &client,
        "suggest_chain",
        json!({ "recordingId": "demo", "goal": "clearSpeech" }),
    )
    .await["proposalId"]
        .clone();
    call(
        &client,
        "preview_chain",
        json!({ "proposalId": id, "recordingId": "demo", "seconds": 3 }),
    )
    .await;
    call(&client, "apply_chain", json!({ "proposalId": id })).await;
    assert_ne!(rig.chain().await, before);
    // Its own change goes back without a question; one with the user's edit in it doesn't.
    let mut edited = rig.chain().await;
    edited["bypassed"] = json!(true);
    rig.direct().call("chain.set", edited).await.unwrap();
    call(&client, "undo", json!({})).await;
    assert_eq!(yes.1.lock().unwrap().len(), 2);
    assert_eq!(rig.chain().await, before);
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rest_of_yap_can_be_set() {
    let rig = Rig::start(json!({ "sensitive": "ask" })).await;
    let client = rig.in_process(Says::new(Answer::Once)).await;
    let setting = |key: &'static str| {
        let engine = rig.direct();
        async move { engine.state().await.unwrap()["settings"][key].clone() }
    };
    call(&client, "mute_microphone", json!({})).await;
    assert_eq!(setting("muted").await, json!(true));
    call(&client, "unmute_microphone", json!({})).await;
    assert_eq!(setting("muted").await, json!(false));
    call(&client, "set_input_gain", json!({ "gainDb": 3 })).await;
    assert_eq!(setting("gainDb").await.as_f64(), Some(3.0));
    call(&client, "set_monitoring", json!({ "enabled": true })).await;
    assert_eq!(setting("monitorEnabled").await, json!(true));
    assert!(
        refused(&client, "set_devices", json!({ "microphone": "nonsense" }))
            .await
            .contains("list_devices")
    );
    call(&client, "stop_sounds", json!({})).await;

    call(&client, "save_preset", json!({ "name": "One" })).await;
    assert!(
        refused(&client, "save_preset", json!({ "name": "one" }))
            .await
            .contains("replace")
    );
    let bypass = call(&client, "set_chain_bypass", json!({ "bypassed": true })).await;
    assert_eq!(bypass["bypassed"], json!(true));
    let saved = call(&client, "get_preset", json!({ "name": "One" })).await;
    assert_eq!(saved["name"], json!("One"));
    call(&client, "load_preset", json!({ "name": "One" })).await;
    call(&client, "undo", json!({})).await;
    assert_eq!(
        rig.chain().await["bypassed"],
        json!(true),
        "back to before the preset"
    );
    call(&client, "delete_preset", json!({ "name": "One" })).await;
    assert!(
        !call(&client, "list_presets", json!({}))
            .await
            .to_string()
            .contains("One")
    );

    let mixer = call(&client, "get_mixer", json!({})).await;
    let channel = mixer["channels"][0]["id"].clone();
    let set = call(
        &client,
        "set_mixer_channel",
        json!({ "channelId": channel, "level": 0.5 }),
    )
    .await;
    assert_eq!(set["now"]["level"].as_f64(), Some(0.5), "{set}");
    assert_eq!(
        call(&client, "undo", json!({})).await["moreToUndo"],
        json!(0)
    );
    let back = call(&client, "get_mixer", json!({})).await;
    assert_eq!(back["channels"][0]["level"], mixer["channels"][0]["level"]);
    assert!(
        refused(
            &client,
            "set_app_volume",
            json!({ "exe": "nobody.exe", "volume": 1 })
        )
        .await
        .contains("no such app")
    );
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_analysis_the_user_sends_is_found_by_the_agent() {
    let rig = Rig::start(json!({})).await;
    let client = rig.client(modern()).await;
    let filter = SubscriptionFilter::builder()
        .resource_subscriptions(["yap://jobs", "yap://chain", "yap://no"])
        .build();
    let mut news = client.listen(filter).await.unwrap();
    let mut next = async || {
        let news = tokio::time::timeout(Duration::from_secs(10), news.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let ServerNotification::ResourceUpdatedNotification(news) = news else {
            panic!("{news:?}")
        };
        news.params.uri
    };
    tokio::time::sleep(Duration::from_millis(300)).await;

    let wav = rig.folder.path().join("take.wav");
    std::fs::write(
        &wav,
        render::wav(&synth::voice(48_000, 5.0, &synth::Voice::default())),
    )
    .unwrap();
    let sent = rig
        .command()
        .arg("send-analysis")
        .arg(&wav)
        .arg("warmVoice")
        .output()
        .await
        .unwrap();
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stderr)
    );
    assert_eq!(next().await, "yap://jobs");
    // For an agent nobody can notify: how yap is says that there is one.
    let status = call(&client, "get_status", json!({})).await;
    let jobs = call(&client, "list_jobs", json!({})).await;
    assert_eq!(status["analysesSent"], json!(1));
    assert_eq!(
        status["newAnalyses"]["jobs"][0]["id"],
        jobs["jobs"][0]["id"]
    );
    assert_eq!(jobs["jobs"][0]["new"], json!(true));
    let job = call(
        &client,
        "get_job",
        json!({ "jobId": jobs["jobs"][0]["id"] }),
    )
    .await;
    assert_eq!(job["event"], json!("analysis.completed"));
    assert_eq!(job["goal"], json!("warmVoice"));
    assert_eq!(job["pluginIds"], json!([FIXTURE_CLASS]));
    assert!(!job.to_string().contains("take.wav"));
    // Once read, it is not new any more.
    let status = call(&client, "get_status", json!({})).await;
    assert_eq!(status.get("newAnalyses"), None);
    let jobs = call(&client, "list_jobs", json!({})).await;
    assert_eq!(jobs["jobs"][0]["new"], json!(false));
    // And on from there: a proposal for that recording.
    call(
        &client,
        "suggest_chain",
        json!({ "recordingId": job["recordingId"], "goal": job["goal"] }),
    )
    .await;

    let mut chain = rig.chain().await;
    chain["bypassed"] = json!(true);
    rig.direct().call("chain.set", chain).await.unwrap();
    assert_eq!(next().await, "yap://chain");
    client.cancel().await.unwrap();
    rig.stop().await;
}

/// What yap's window hands over, through the program as the window runs it.
#[tokio::test(flavor = "multi_thread")]
async fn an_analysis_from_the_window_is_taken_and_nothing_else_is() {
    use tokio::io::AsyncWriteExt;
    let rig = Rig::start(json!({})).await;
    let send = async |what: Value| {
        let mut child = rig
            .command()
            .arg("take-analysis")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        // One that is too long is refused before it is read to its end.
        let _ = input.write_all(what.to_string().as_bytes()).await;
        drop(input);
        child.wait_with_output().await.unwrap()
    };
    let clip = synth::voice(48_000, 5.0, &synth::Voice::default());
    let analysis = json!(yap_voice::measure::analyze(&clip));
    let good = json!({
        "analysis": analysis, "goal": "polishedRap",
        "suggestedChain": { "bypassed": false, "effects": [] },
    });
    let sent = send(good.clone()).await;
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stderr)
    );
    let id = String::from_utf8(sent.stdout).unwrap().trim().to_owned();

    for (at, value) in [
        ("/analysis/audio", json!("UklGRg==")),
        ("/recording", json!("C:/take.wav")),
        ("/analysis/tone", json!("x".repeat(70_000))),
        ("/goal", json!("loud")),
    ] {
        let mut bad = good.clone();
        let (parent, key) = at.rsplit_once('/').unwrap();
        bad.pointer_mut(parent).unwrap()[key] = value;
        assert!(!send(bad).await.status.success(), "{at}");
    }

    let client = rig.client(modern()).await;
    let status = call(&client, "get_status", json!({})).await;
    assert_eq!(
        status["newAnalyses"]["jobs"].as_array().unwrap().len(),
        1,
        "{status}"
    );
    let job = call(&client, "get_job", json!({ "jobId": id })).await;
    assert_eq!(job["goal"], json!("polishedRap"));
    assert_eq!(job["analysis"], analysis);
    assert!(job["suggestedChain"]["effects"].is_array());
    assert_eq!(job.get("recordingId"), None);
    client.cancel().await.unwrap();
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_yap_it_still_measures() {
    let folder = tempfile::tempdir().unwrap();
    let mut command = tokio::process::Command::new(YAP_MCP);
    command
        .args(["--pipe", r"\\.\pipe\yap-mcp-test.nobody", "--data"])
        .arg(folder.path())
        .arg("--plugins")
        .arg(folder.path().join("none"));
    let client = me()
        .serve_with_lifecycle(TokioChildProcess::new(command).unwrap(), modern())
        .await
        .unwrap();
    let status = call(&client, "get_status", json!({})).await;
    assert_eq!(status["yap"]["running"], json!(false));
    call(
        &client,
        "analyze_recording",
        json!({ "recordingId": "demo" }),
    )
    .await;
    assert!(
        refused(&client, "get_chain", json!({}))
            .await
            .contains("yap is not running")
    );
    assert_eq!(
        call(&client, "list_plugins", json!({})).await["installed"],
        json!(0)
    );
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_web_app_signs_in_at_the_pc_and_then_works() {
    use yap_mcp::remote::{Grants, router};
    // The file allows a sensitive tool; from the web it is off all the same.
    let rig = Rig::start(json!({ "sensitive": "ask" })).await;
    let pc = Arc::new(AtThePc {
        page: Mutex::default(),
        right: true.into(),
    });
    let server = YapServer::new(Setup {
        engine: rig.direct(),
        plugins: Plugins {
            list: rig.folder.path().join("plugins.json"),
            worker: YAP_MCP.into(),
        },
        store: Store::open(rig.folder.path().into()).unwrap(),
        ask: pc.clone(),
    });
    let grants = Grants::new(rig.folder.path());
    let app = router(
        "https://mcp.example.com".into(),
        server,
        pc.clone(),
        grants.clone(),
        None,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // Outside: told where to sign in, and nothing else.
    let shut = http(port, "POST", "/mcp", JSON, "{}").await;
    assert_eq!(shut.status, 401);
    let at = shut.header("www-authenticate").unwrap();
    assert!(at.contains("https://mcp.example.com/.well-known/oauth-protected-resource/mcp"));
    let about = http(
        port,
        "GET",
        "/.well-known/oauth-protected-resource/mcp",
        "",
        "",
    )
    .await
    .json();
    assert_eq!(about["resource"], "https://mcp.example.com/mcp");
    let meta = http(
        port,
        "GET",
        "/.well-known/oauth-authorization-server",
        "",
        "",
    )
    .await;
    assert_eq!(meta.header("cache-control"), Some("no-store"));
    assert_eq!(meta.json()["issuer"], about["authorization_servers"][0]);

    // Strangers don't get far.
    let other = json!({ "redirect_uris": ["https://evil.example/cb"] }).to_string();
    assert_eq!(
        http(port, "POST", "/register", JSON, &other).await.status,
        400
    );
    let made = http(
        port,
        "POST",
        "/register",
        JSON,
        &json!({ "redirect_uris": [BACK] }).to_string(),
    )
    .await;
    assert_eq!(made.status, 201);
    let client = made.json()["client_id"].as_str().unwrap().to_owned();
    let astray = http(
        port,
        "GET",
        &format!("/authorize?client_id={client}&redirect_uri=https://evil.example/cb"),
        "",
        "",
    )
    .await;
    assert_eq!((astray.status, astray.header("location")), (400, None));

    // The wrong number is a no.
    pc.right.store(false, Ordering::Relaxed);
    let back = sign_in(port, &pc, &client).await;
    assert_eq!(part(&back, "error").as_deref(), Some("access_denied"));
    assert_eq!(part(&back, "code"), None);
    pc.right.store(true, Ordering::Relaxed);
    let back = sign_in(port, &pc, &client).await;
    assert!(back.starts_with(BACK));
    assert_eq!(part(&back, "state").as_deref(), Some("s&1"));
    assert_eq!(
        part(&back, "iss").as_deref(),
        Some("https://mcp.example.com")
    );
    let code = part(&back, "code").unwrap();
    let ask = |code: &str, verifier: &str| {
        format!(
            "grant_type=authorization_code&client_id={client}&code={code}&redirect_uri={BACK}&code_verifier={verifier}"
        )
    };
    // Someone else with the code but not the verifier uses it up.
    assert_eq!(
        http(port, "POST", "/token", FORM, &ask(&code, "x"))
            .await
            .status,
        400
    );
    assert_eq!(
        http(port, "POST", "/token", FORM, &ask(&code, VERIFIER))
            .await
            .status,
        400
    );
    let code = part(&sign_in(port, &pc, &client).await, "code").unwrap();
    let first = http(port, "POST", "/token", FORM, &ask(&code, VERIFIER)).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let refresh = first.json()["refresh_token"].as_str().unwrap().to_owned();
    let next = http(
        port,
        "POST",
        "/token",
        FORM,
        &format!("grant_type=refresh_token&client_id={client}&refresh_token={refresh}"),
    )
    .await;
    let next = next.json();
    let token = next["access_token"].as_str().unwrap();
    let kept = std::fs::read_to_string(rig.folder.path().join("remote.json")).unwrap();
    assert!(
        !kept.contains(token) && !kept.contains(&refresh),
        "only hashes are kept"
    );

    // Inside, as a client from before 2026-07-28 that has no session.
    let with = format!(
        "Authorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-11-25\r\n{JSON}"
    );
    let rpc = |method: &str, params: Value| {
        let (with, body) = (
            with.clone(),
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string(),
        );
        async move {
            let got = http(port, "POST", "/mcp", &with, &body).await;
            assert_eq!(got.status, 200, "{}", got.body);
            got.json()["result"].clone()
        }
    };
    let hello = rpc("initialize", json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "x", "version": "1" } })).await;
    assert_eq!(hello["serverInfo"]["name"], "yap");
    assert_eq!(hello["capabilities"].get("events"), None);
    let none = http(
        port,
        "POST",
        "/mcp",
        &with,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "events/list" }).to_string(),
    )
    .await;
    assert_eq!(none.json()["error"]["code"], -32601, "off unless asked for");
    let tools = rpc("tools/list", json!({})).await.to_string();
    assert!(tools.contains("apply_chain") && !tools.contains("delete_preset"));
    let call = |name: &'static str, arguments: Value| {
        rpc(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )
    };
    let off = call("delete_preset", json!({ "name": "x" })).await;
    assert_eq!(off["isError"], true, "{off}");
    assert_eq!(
        call("get_status", json!({})).await["structuredContent"]["yap"]["running"],
        true
    );

    // Work lasts from one request to the next.
    let before = rig.chain().await;
    let made = call(
        "suggest_chain",
        json!({ "recordingId": "demo", "goal": "clearSpeech" }),
    )
    .await;
    let id = made["structuredContent"]["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        "preview_chain",
        json!({ "proposalId": id, "recordingId": "demo", "seconds": 5 }),
    )
    .await;
    let done = call("apply_chain", json!({ "proposalId": id })).await;
    assert_eq!(done["structuredContent"]["applied"], true, "{done}");
    assert_ne!(rig.chain().await, before);
    call("undo", json!({})).await;
    assert_eq!(rig.chain().await, before);
    let history = call("get_history", json!({})).await.to_string();
    assert!(history.contains("Claude on the web"), "{history}");

    // Signed out at the PC, it is out at once.
    grants.forget().unwrap();
    assert_eq!(http(port, "POST", "/mcp", &with, "{}").await.status, 401);
    rig.stop().await;
}
