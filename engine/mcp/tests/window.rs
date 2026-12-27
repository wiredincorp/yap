//! The tools for yap's window against the real `yap.exe`: a process of its
//! own with its own pipe, engine and `%APPDATA%`, and a window that is never
//! shown. The yap that may be running on this PC is never reached.
//!
//! They need a desktop to make a window on, so they only run when asked for:
//! `cargo test -p yap-mcp --test window -- --ignored`.
//!
//! Not real here: the user's answers, and hotkeys never reach Windows, since a
//! test must not take the user's keys.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use yap_mcp::permission::Answer;
use yap_mcp::window::{Section, Window};
use yap_voice::{render, synth};

struct Yap {
    window: Child,
    data: tempfile::TempDir,
}

impl Drop for Yap {
    fn drop(&mut self) {
        let _ = self.window.kill();
        let _ = self.window.wait();
    }
}

fn yap_program() -> PathBuf {
    let path = engine_program().with_file_name("yap.exe");
    cargo(&["build", "--quiet", "-p", "yap-gpui", "--bin", "yap"]);
    path
}

fn sounds(folder: &Path) -> Value {
    let text = std::fs::read_to_string(folder.join("MicChain/Soundboard/soundboard.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

impl Yap {
    async fn open(rig: &Rig) -> Self {
        let program = yap_program();
        let data = tempfile::tempdir().unwrap();
        let board = data.path().join("MicChain/Soundboard");
        std::fs::create_dir_all(&board).unwrap();
        let clip = synth::voice(48_000, 2.0, &synth::Voice::default());
        for file in ["horn.wav", "bell.wav"] {
            std::fs::write(board.join(file), render::wav(&clip)).unwrap();
        }
        let list = json!({ "volume": 1.0, "sounds": [
            { "id": "a1", "name": "Horn", "file": "horn.wav", "durationMs": 2000.0, "color": "Pink" },
            { "id": "b2", "name": "Bell", "file": "bell.wav", "durationMs": 2000.0, "color": "Red" },
        ] });
        std::fs::write(board.join("soundboard.json"), list.to_string()).unwrap();
        let folder = data.path().join("MicChain");
        std::fs::write(folder.join("ui.json"), r#"{"SetupGuideSeen":true}"#).unwrap();
        let plugins = json!([{ "path": "C:\\x\\Thing.vst3", "classId": FIXTURE_CLASS,
            "name": "Thing", "vendor": "Maker", "subCategories": "Fx|EQ" }]);
        std::fs::write(folder.join("plugin-scan.json"), plugins.to_string()).unwrap();
        let window = Command::new(program)
            .args(["--pipe", &rig.pipe, "--ephemeral", "--unseen", "--engine"])
            .arg(engine_program())
            .env("APPDATA", data.path())
            .env("LOCALAPPDATA", data.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let yap = Self { window, data };
        let there = Window::of(&rig.direct());
        for _ in 0..150 {
            if there.state().await.is_ok() {
                return yap;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("yap's window did not answer");
    }
}

fn policy() -> Value {
    json!({ "edit": "allow", "sensitive": "ask" })
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "opens yap's own window, unseen"]
async fn sounds_and_hotkeys_change_as_in_the_window_and_go_back() {
    let rig = Rig::start(policy()).await;
    let yap = Yap::open(&rig).await;
    let says = Says::new(Answer::Once);
    let client = rig.in_process(Arc::clone(&says)).await;

    let before = call(&client, "list_sounds", json!({})).await;
    assert_eq!(before["found"], json!(2), "{before}");
    assert!(!before.to_string().contains(".wav"), "no files: {before}");
    let edited = call(
        &client,
        "edit_sound",
        json!({ "soundId": "a1", "name": "Air horn", "color": "blue", "volume": 0.5,
            "startMs": 250, "endMs": 900 }),
    )
    .await;
    assert_eq!(edited["canBeUndone"], json!(true));
    let list = call(&client, "list_sounds", json!({ "search": "air" })).await;
    let horn = &list["sounds"][0];
    assert_eq!(
        (&horn["name"], &horn["color"]),
        (&json!("Air horn"), &json!("Blue"))
    );
    assert_eq!(
        (&horn["startMs"], &horn["endMs"]),
        (&json!(250.0), &json!(900.0))
    );
    // It is what yap itself writes down.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let saved = sounds(yap.data.path());
    assert_eq!(saved["sounds"][0]["name"], "Air horn", "{saved}");
    assert_eq!(saved["sounds"][0]["file"], "horn.wav");

    for (arguments, why) in [
        (json!({ "soundId": "zz", "name": "x" }), "no such sound"),
        (
            json!({ "soundId": "a1", "color": "Mauve" }),
            "color is one of",
        ),
        (json!({ "soundId": "a1", "volume": 3 }), "from 0 to 2"),
        (
            json!({ "soundId": "a1", "startMs": 890, "endMs": 900 }),
            "must stay",
        ),
        (json!({ "soundId": "a1", "endMs": 9000 }), "ms long"),
        (json!({ "soundId": "a1", "name": " " }), "1 to 48"),
        (json!({ "soundId": "a1" }), "what to change"),
    ] {
        let error = refused(&client, "edit_sound", arguments.clone()).await;
        assert!(error.contains(why), "{arguments}: {error}");
    }

    call(&client, "arrange_sounds", json!({})).await;
    call(&client, "set_soundboard_volume", json!({ "volume": 0.25 })).await;
    let made = call(&client, "duplicate_sound", json!({ "soundId": "a1" })).await;
    let copy = made["made"].as_str().unwrap().to_owned();
    let now = call(&client, "list_sounds", json!({})).await;
    let order: Vec<&str> = now["sounds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["Bell", "Air horn", "Air horn 2"]);
    assert_eq!(now["volume"], json!(0.25));

    // A hotkey that another action has moves, and an undo gives it back.
    call(
        &client,
        "set_hotkey",
        json!({ "action": "mute", "keys": "alt+ctrl+m" }),
    )
    .await;
    call(
        &client,
        "set_hotkey",
        json!({ "action": "pad:a1", "keys": "alt + control+M" }),
    )
    .await;
    assert!(
        says.1.lock().unwrap()[1]
            .details
            .iter()
            .any(|d| d.contains("\"Mute\" loses")),
    );
    let keys = async |action: &str| -> Value {
        let all = call(&client, "list_hotkeys", json!({})).await;
        all["hotkeys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["action"] == action)
            .map_or(Value::Null, |h| h["keys"].clone())
    };
    assert_eq!(
        (keys("mute").await, keys("pad:a1").await),
        (Value::Null, json!("Ctrl+Alt+M"))
    );
    call(&client, "undo", json!({})).await;
    assert_eq!(
        (keys("mute").await, keys("pad:a1").await),
        (json!("Ctrl+Alt+M"), Value::Null)
    );
    for (action, text) in [
        ("mute", "M"),
        ("mute", "Ctrl+F12"),
        ("pad:zz", "F9"),
        ("quit", "F9"),
    ] {
        refused(
            &client,
            "set_hotkey",
            json!({ "action": action, "keys": text }),
        )
        .await;
    }

    // What was made by a duplicate goes with it, and the shared file stays.
    call(&client, "undo", json!({})).await; // the first hotkey
    call(&client, "undo", json!({})).await; // the copy
    let now = call(&client, "list_sounds", json!({})).await;
    assert!(!now.to_string().contains(&copy));
    let board = yap.data.path().join("MicChain/Soundboard");
    assert!(board.join("horn.wav").is_file());

    // The rest goes back too, one by one, to just what there was.
    for left in [2, 1, 0] {
        assert_eq!(
            call(&client, "undo", json!({})).await["moreToUndo"],
            json!(left)
        );
    }
    let after = call(&client, "list_sounds", json!({})).await;
    assert_eq!(after, before);
    refused(&client, "undo", json!({})).await;

    // Audio is stopped, so nothing plays and nobody is asked.
    let asked = says.1.lock().unwrap().len();
    let error = refused(&client, "play_sound", json!({ "soundId": "a1" })).await;
    assert!(error.contains("audio is stopped"), "{error}");
    assert_eq!(says.1.lock().unwrap().len(), asked);

    let gone = call(&client, "delete_sound", json!({ "soundId": "b2" })).await;
    assert_eq!(gone["canBeUndone"], json!(false));
    assert!(!board.join("bell.wav").exists() && board.join("horn.wav").exists());
    drop(yap);
    rig.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "opens yap's own window, unseen"]
async fn looks_themes_and_the_rest_of_the_window() {
    let rig = Rig::start(policy()).await;
    let yap = Yap::open(&rig).await;
    let client = rig.in_process(Says::new(Answer::Once)).await;

    let before = call(&client, "get_appearance", json!({})).await;
    let look = json!({ "mode": "System", "background": "Solid", "tint": "#336699",
        "tintPercent": 70, "scalePercent": 125, "lists": "Compact", "levels": "Waves",
        "mixerLayout": "List", "mixerSize": "Small", "mixerPlace": "Left", "mixerLevels": "Hidden",
        "soundboardView": "List", "pages": { "Mixer": false }, "footer": { "Delay": false } });
    let now = call(&client, "set_appearance", look.clone()).await;
    for (key, value) in look.as_object().unwrap() {
        let set = &now["now"][key];
        match value.as_object() {
            Some(parts) => parts
                .iter()
                .for_each(|(k, v)| assert_eq!(&set[k], v, "{key}")),
            None if value.is_number() => assert_eq!(set.as_f64(), value.as_f64(), "{key}"),
            None => assert_eq!(set, value, "{key}"),
        }
    }
    for bad in [
        json!({ "scalePercent": 300 }),
        json!({ "mode": "Blue" }),
        json!({ "pages": { "Headphones": false } }),
        json!({ "footer": { "Mic": false, "Key": false, "Levels": false, "Delay": false,
            "Mute": false, "Listen": false, "Power": false, "Headphones": false } }),
        json!({ "mode": "Light", "tint": "red" }),
        json!({}),
    ] {
        refused(&client, "set_appearance", bad).await;
    }
    let same = call(&client, "get_appearance", json!({})).await;
    assert_eq!(
        same["look"], now["now"],
        "nothing of a refused change is done"
    );

    let error = refused(
        &client,
        "create_theme",
        json!({ "name": "Dark on dark", "light": false,
            "colors": { "window": "#101010", "text": "#202020" } }),
    )
    .await;
    assert!(error.contains("contrast"), "{error}");
    let theme = call(
        &client,
        "create_theme",
        json!({ "name": "Deep sea", "light": false,
            "colors": { "window": "#0A1A2A", "text": "#E8F4FF", "accent": "#4FD0E0" } }),
    )
    .await;
    let made = call(&client, "get_appearance", json!({})).await;
    assert_eq!(made["darkTheme"], theme["made"]);
    assert_eq!(made["look"]["mode"], json!("System"));
    call(
        &client,
        "use_theme",
        json!({ "themeId": "nord", "light": false }),
    )
    .await;
    refused(
        &client,
        "use_theme",
        json!({ "themeId": "nord", "light": true }),
    )
    .await;
    for _ in 0..3 {
        call(&client, "undo", json!({})).await;
    }
    let after = call(&client, "get_appearance", json!({})).await;
    assert_eq!(after, before, "all of it is as it was");

    // Someone else changes the same thing: nothing is overwritten unasked.
    let window = Window::of(&rig.direct());
    let state = window.state().await.unwrap();
    let stale = state["looks"]["revision"].clone();
    let dark = json!([{ "do": "look", "levels": "Classic" }]);
    window.change(Section::Looks, &stale, &dark).await.unwrap();
    let error = window
        .change(Section::Looks, &stale, &dark)
        .await
        .unwrap_err();
    assert!(error.contains("meanwhile"), "{error}");
    let mixed = json!([{ "do": "sortSounds" }]);
    assert!(
        window
            .change(Section::Moment, &Value::Null, &mixed)
            .await
            .is_err()
    );

    let shelf = call(&client, "list_plugin_shelf", json!({ "search": "thing" })).await;
    let key = shelf["plugins"][0]["key"].clone();
    assert!(!shelf.to_string().contains("vst3"));
    call(
        &client,
        "mark_plugin",
        json!({ "pluginKey": key, "favorite": true }),
    )
    .await;
    call(
        &client,
        "mark_plugin",
        json!({ "pluginKey": key, "hidden": true }),
    )
    .await;
    let marks = async || {
        let shelf = call(&client, "list_plugin_shelf", json!({})).await;
        let plugin = &shelf["plugins"][0];
        (
            plugin["favorite"] == json!(true),
            plugin["hidden"] == json!(true),
        )
    };
    assert_eq!(marks().await, (false, true));
    call(&client, "undo", json!({})).await;
    assert_eq!(marks().await, (true, false));
    call(&client, "undo", json!({})).await;
    assert_eq!(marks().await, (false, false));

    call(&client, "show_page", json!({ "page": "Hotkeys" })).await;
    let page = call(&client, "get_appearance", json!({})).await["page"].clone();
    assert_eq!(page, json!("Hotkeys"));

    // yap's own chains, by the usual way of a proposal.
    let starters = call(&client, "list_starters", json!({})).await;
    assert!(starters["starters"].as_array().unwrap().len() >= 8);
    let proposal = call(&client, "propose_starter", json!({ "name": "podcast" })).await;
    let id = proposal["proposalId"].clone();
    assert!(
        refused(&client, "apply_chain", json!({ "proposalId": id }))
            .await
            .contains("preview")
    );
    call(
        &client,
        "preview_chain",
        json!({ "proposalId": id, "recordingId": "demo", "seconds": 4 }),
    )
    .await;
    call(&client, "apply_chain", json!({ "proposalId": id })).await;
    assert_eq!(rig.chain().await["effects"].as_array().unwrap().len(), 5);
    call(&client, "undo", json!({})).await;

    let eq = call(
        &client,
        "read_eq_text",
        json!({ "text": "Preamp: -6.1 dB\nFilter 1: ON LSC Fc 105 Hz Gain 6.4 dB Q 0.70\nFilter 2: ON PK Fc 8800 Hz Gain 5.1 dB Q 1.42" }),
    )
    .await;
    assert_eq!(eq["effect"]["bands"].as_array().unwrap().len(), 2, "{eq}");
    refused(&client, "read_eq_text", json!({ "text": "hello" })).await;
    // It fits where effects are taken, as it is.
    let settings = call(&client, "get_audio_settings", json!({})).await;
    let revision = settings["settings"]["headphones"]["chain"]["revision"].clone();
    let set = call(
        &client,
        "set_headphone_effects",
        json!({ "effects": [eq["effect"]], "baseRevision": revision }),
    )
    .await;
    assert_eq!(
        set["now"]["chain"]["effects"][0]["bands"],
        eq["effect"]["bands"]
    );

    // The window hears of presets that change without it.
    call(&client, "save_preset", json!({ "name": "One" })).await;
    call(
        &client,
        "rename_preset",
        json!({ "name": "One", "newName": "Two" }),
    )
    .await;
    let mut told = false;
    for _ in 0..40 {
        // Exporting is only offered for a preset the window knows.
        let ask = json!([{ "do": "choose", "what": "exportPreset", "of": "One" }]);
        let error = window.change(Section::Moment, &Value::Null, &ask).await;
        told = error.is_err();
        if told {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(told, "the old name is gone there too");
    drop(yap);
    rig.stop().await;
}
