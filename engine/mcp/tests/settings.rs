//! The tools for the mixer, headphones, presets and audio options, against a
//! real `yap-engine` of its own that keeps its settings in memory. No audio
//! is started, so what they sound like is not tested here.

mod common;

use common::*;
use serde_json::{Value, json};
use yap_mcp::permission::Answer;

fn channel<'a>(mixer: &'a Value, id: &str) -> &'a Value {
    mixer["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mixer_takes_effects_groups_and_mixes_and_gives_them_back() {
    let rig = Rig::start(json!({ "edit": "allow", "sensitive": "ask" })).await;
    let says = Says::new(Answer::Once);
    let client = rig.in_process(says.clone()).await;
    let mixer = async || call(&client, "get_mixer", json!({})).await;

    let group = call(&client, "add_app_group", json!({ "name": " Games " })).await;
    let id = group["channelId"].as_str().unwrap().to_owned();
    call(
        &client,
        "set_mixer_channel",
        json!({ "channelId": id, "name": "Play", "level": 0.4, "stream": 0.3, "monitor": 0.8, "muted": true }),
    )
    .await;
    let now = mixer().await;
    assert_eq!(channel(&now, &id)["name"], "Play");
    assert_eq!(channel(&now, &id)["muted"], json!(true));

    let base = channel(&now, &id)["chain"]["revision"].clone();
    let effects = json!([{ "effect": "highPass", "settings": { "frequencyHz": 120 } }, { "effect": "compressor" }]);
    let set = call(
        &client,
        "set_channel_effects",
        json!({ "channelId": id, "effects": effects, "baseRevision": base }),
    )
    .await;
    let chain = &set["now"]["chain"]["effects"];
    assert_eq!(chain.as_array().unwrap().len(), 3, "and a limiter: {chain}");
    assert_eq!(chain[2]["effect"], "limiter");
    for (effects, base, why) in [
        (json!([{ "effect": "gain" }]), base.clone(), "not the ones"),
        (
            json!([{ "plugin": FIXTURE_CLASS }]),
            set["now"]["chain"]["revision"].clone(),
            "built-in",
        ),
        (
            json!([{ "effect": "gain", "settings": { "gainDb": 24 } }]),
            set["now"]["chain"]["revision"].clone(),
            "louder",
        ),
    ] {
        let error = refused(
            &client,
            "set_channel_effects",
            json!({ "channelId": id, "effects": effects, "baseRevision": base }),
        )
        .await;
        assert!(error.contains(why), "{error}");
    }
    assert_eq!(call(&client, "undo", json!({})).await["moreToUndo"], 1);
    let now = mixer().await;
    assert_eq!(channel(&now, &id)["chain"]["effects"], json!([]));

    // The user moves the fader: an undo asks before it takes that away.
    rig.direct()
        .call("channels.set", json!({ "id": id, "level": 0.9 }))
        .await
        .unwrap();
    drop(client);
    let careful = Rig::start(json!({ "edit": "ask" })).await;
    let no = careful.in_process(Says::new(Answer::No)).await;
    let error = refused(
        &no,
        "set_mixer_channel",
        json!({ "channelId": "apps", "level": 0.1 }),
    )
    .await;
    assert!(error.contains("did not allow"), "{error}");
    drop(no);
    careful.stop().await;

    let client = rig.in_process(says.clone()).await;
    let mix = call(&client, "add_mix", json!({ "name": "Recorder" })).await;
    let mix_id = mix["mixId"].clone();
    call(
        &client,
        "set_mix",
        json!({ "mixId": mix_id, "mic": 0.5, "levels": { id.as_str(): 0.7 }, "muted": true }),
    )
    .await;
    let details = says.1.lock().unwrap().last().unwrap().details.join("\n");
    assert!(details.contains("Your microphone from"), "{details}");
    refused(
        &client,
        "set_mix",
        json!({ "mixId": mix_id, "outputs": ["nowhere"] }),
    )
    .await;
    refused(
        &client,
        "set_mix",
        json!({ "mixId": mix_id, "levels": { "nobody": 1 } }),
    )
    .await;
    call(&client, "undo", json!({})).await;
    let raw = &mixer_now(&rig).await["mixes"][0];
    assert_eq!(raw["muted"], json!(false));
    assert_eq!(raw["levels"][&id].as_f64().unwrap_or(0.0), 0.0);
    call(&client, "remove_mix", json!({ "mixId": mix_id })).await;
    refused(&client, "remove_app_group", json!({ "channelId": "apps" })).await;
    call(&client, "remove_app_group", json!({ "channelId": id })).await;
    let now = mixer_now(&rig).await;
    assert!(now["mixes"].as_array().unwrap().is_empty() && !now.to_string().contains("Play"));
    rig.stop().await;
}

async fn mixer_now(rig: &Rig) -> Value {
    rig.direct()
        .call("channels.list", Value::Null)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_undo_asks_before_it_takes_away_what_the_user_did_since() {
    let rig = Rig::start(json!({ "edit": "ask" })).await;
    let says = Says::new(Answer::Once);
    let client = rig.in_process(says.clone()).await;
    call(
        &client,
        "set_mixer_channel",
        json!({ "channelId": "apps", "level": 0.4 }),
    )
    .await;
    assert_eq!(says.1.lock().unwrap().len(), 1);
    // Another setting of the same channel is none of its business.
    let set = async |patch: Value| rig.direct().call("channels.set", patch).await.unwrap();
    set(json!({ "id": "apps", "muted": true })).await;
    call(&client, "undo", json!({})).await;
    assert_eq!(says.1.lock().unwrap().len(), 1, "its own change, untouched");
    call(
        &client,
        "set_mixer_channel",
        json!({ "channelId": "apps", "level": 0.4 }),
    )
    .await;
    set(json!({ "id": "apps", "level": 0.9 })).await;
    call(&client, "undo", json!({})).await;
    let asked = says.1.lock().unwrap().clone();
    assert_eq!(asked.len(), 3);
    assert!(asked[2].details[1].contains("changed again"), "{asked:?}");
    let now = mixer_now(&rig).await;
    assert_eq!(channel(&now, "apps")["level"].as_f64(), Some(1.0));
    assert_eq!(channel(&now, "apps")["muted"], json!(true));
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn headphones_and_audio_options_always_ask_and_go_back() {
    let rig = Rig::start(json!({ "sensitive": "allow" })).await;
    let says = Says::new(Answer::Once);
    let client = rig.in_process(says.clone()).await;
    let settings =
        async || call(&client, "get_audio_settings", json!({})).await["settings"].clone();
    let before = settings().await;

    let base = before["headphones"]["chain"]["revision"].clone();
    call(
        &client,
        "set_headphone_effects",
        json!({ "effects": [{ "effect": "equalizer", "bands": [
            { "shape": "bell", "frequencyHz": 3000, "gainDb": -2, "q": 1, "enabled": true }] }],
            "baseRevision": base }),
    )
    .await;
    call(&client, "set_headphones", json!({ "gainDb": -3 })).await;
    call(
        &client,
        "set_audio_options",
        json!({ "marginMs": 4, "lowLatency": false }),
    )
    .await;
    let now = settings().await;
    assert_eq!(now["enginePreset"], "custom");
    assert_eq!(now["marginMs"].as_f64(), Some(4.0));
    assert_eq!(now["headphones"]["gainDb"].as_f64(), Some(-3.0));
    assert_eq!(says.1.lock().unwrap().len(), 3, "asked for each");

    for (tool, arguments) in [
        ("set_headphones", json!({ "gainDb": 20 })),
        ("set_headphones", json!({ "output": "nowhere" })),
        ("set_audio_options", json!({ "marginMs": 90 })),
        ("set_audio_options", json!({ "asioDriver": "nobody's" })),
        (
            "set_audio_options",
            json!({ "enginePreset": "auto", "marginMs": 5 }),
        ),
        ("set_audio_options", json!({})),
        ("resume_plugins", json!({ "instanceId": "none" })),
    ] {
        refused(&client, tool, arguments).await;
    }
    assert_eq!(
        says.1.lock().unwrap().len(),
        3,
        "nonsense isn't asked about"
    );
    for _ in 0..3 {
        call(&client, "undo", json!({})).await;
    }
    let after = settings().await;
    for key in ["marginMs", "lowLatency", "headphones"] {
        assert_eq!(after[key], before[key], "{key}");
    }
    assert_eq!(says.1.lock().unwrap().len(), 3, "its own changes");

    // What only looks.
    for tool in ["list_cables", "list_asio_drivers", "get_plugin_health"] {
        let out = call(&client, tool, json!({})).await.to_string();
        assert!(!out.contains("Users\\\\"), "{tool}: {out}");
    }
    let error = refused(&client, "get_delay", json!({})).await;
    assert!(error.contains("not running"), "{error}");
    let error = refused(&client, "measure_levels", json!({ "seconds": 1 })).await;
    assert!(error.contains("audio is stopped"), "{error}");
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn presets_are_renamed_and_copied_and_a_closed_window_is_said_so() {
    let rig = Rig::start(json!({ "edit": "allow" })).await;
    let client = rig.in_process(Says::new(Answer::No)).await;
    let names = async || call(&client, "list_presets", json!({})).await["presets"].clone();
    call(&client, "save_preset", json!({ "name": "One" })).await;
    let one = call(&client, "get_preset", json!({ "name": "One" })).await["chain"].clone();
    let copy = call(&client, "duplicate_preset", json!({ "name": "One" })).await;
    assert_eq!(copy["made"], "One 2");
    call(
        &client,
        "rename_preset",
        json!({ "name": "One", "newName": "one" }),
    )
    .await;
    call(
        &client,
        "rename_preset",
        json!({ "name": "one", "newName": "Best" }),
    )
    .await;
    assert_eq!(names().await, json!(["Best", "One 2"]));
    let best = call(&client, "get_preset", json!({ "name": "Best" })).await;
    assert_eq!(best["chain"], one);
    for (from, to) in [
        ("Best", "ONE 2"),
        ("None", "x"),
        ("Best", " "),
        ("Best", "a\nb"),
    ] {
        refused(
            &client,
            "rename_preset",
            json!({ "name": from, "newName": to }),
        )
        .await;
    }
    assert_eq!(names().await, json!(["Best", "One 2"]));
    for tool in [
        "list_sounds",
        "list_hotkeys",
        "get_appearance",
        "list_starters",
    ] {
        let error = refused(&client, tool, json!({})).await;
        assert!(error.contains("window is closed"), "{tool}: {error}");
    }
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn proposals_recordings_and_apps_are_looked_up() {
    let rig = Rig::start(json!({ "edit": "allow", "sensitive": "ask" })).await;
    let says = Says::new(Answer::Once);
    let client = rig.in_process(says.clone()).await;

    let made = call(
        &client,
        "suggest_chain",
        json!({ "recordingId": "demo", "goal": "clearSpeech" }),
    )
    .await;
    let again = call(
        &client,
        "get_proposal",
        json!({ "proposalId": made["proposalId"] }),
    )
    .await;
    assert_eq!(again["proposalId"], made["proposalId"]);
    assert!(!again["changes"].as_array().unwrap().is_empty());

    let voice = yap_voice::synth::voice(48_000, 2.0, &yap_voice::synth::Voice::default());
    let file = rig.folder.path().join("voice.wav");
    std::fs::write(&file, yap_voice::render::wav(&voice)).unwrap();
    let store = yap_mcp::store::Store::open(rig.folder.path().into()).unwrap();
    let id = store.add_recording(&file).unwrap().id;
    call(&client, "forget_recording", json!({ "recordingId": id })).await;
    assert!(store.clip(&id).is_err());
    assert!(file.is_file(), "only yap-mcp's copy goes");

    // Which apps run is not up to a test, so only their absence is.
    for (tool, arguments) in [
        (
            "set_app_group",
            json!({ "exe": "nobody.exe", "channelId": "apps" }),
        ),
        (
            "set_app_shared",
            json!({ "exe": "nobody.exe", "shared": true }),
        ),
    ] {
        let error = refused(&client, tool, arguments).await;
        assert!(error.contains("no such app"), "{tool}: {error}");
    }
    assert!(says.1.lock().unwrap().is_empty(), "nonsense isn't asked");
    rig.stop().await;
}
