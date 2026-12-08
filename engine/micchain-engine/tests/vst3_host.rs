//! Live VST3 hosting against real plugin binaries. Third-party binaries are
//! never committed, so these tests run only when pointed at one:
//!
//! * `YAP_VST3_FIXTURE` — the locally built vst3-rs gain example
//!   (`tools/verify-vst3-fixture.ps1` builds it). Checks processing and that a
//!   parameter edit reaches the audio node.
//! * `YAP_VST3_REUSE` — `PATH|CLASSID` entries separated by `;`, effects that
//!   keep their settings in their state. Checks that an instance reused after
//!   a preset switch matches a newly created one.
//! * `YAP_VST3_EDITOR` — `PATH|CLASSID` of an installed effect with an editor.
//!   Checks load, parameters, state round trip and the native editor window.
//! * `YAP_VST3_MONO` — `PATH|CLASSID|LAYOUT` entries separated by `;`, effects
//!   with a mono main bus on one side or both. `LAYOUT` is `mono` or
//!   `mono-stereo`. Checks that they load and process yap's stereo signal.
//!   Waves shells carry such variants, for example "CLA-76 Mono"
//!   (`375453564336634D6C612D3736206D6F`, mono) and "Reel ADT Mono/Stereo"
//!   (`415453565444725865656C2061647420`, mono-stereo).
//!
//! Without them the tests pass trivially and say so.

use std::sync::Arc;

use micchain_core::chain::{MAX_BLOCK_FRAMES, PluginNode, PluginRef};
use micchain_engine::host::PluginHost;
use tokio::sync::{Mutex, broadcast};

const FIXTURE_CLASS: &str = "5222336E2254004AAA69301AF318797D";
// Some VST3 modules share process-wide state across host threads. Exercise each
// host workflow separately, as yap does with its single plugin thread.
static HOST_TEST: Mutex<()> = Mutex::const_new(());

fn plugin(id: &str, path: &str, class: &str) -> PluginRef {
    PluginRef {
        id: id.into(),
        path: path.into(),
        class_id: class.into(),
        name: "test plugin".into(),
        ..Default::default()
    }
}

fn start() -> (PluginHost, broadcast::Receiver<Arc<str>>) {
    let (events, receiver) = broadcast::channel(256);
    (
        PluginHost::start(events).expect("plugin thread starts"),
        receiver,
    )
}

fn rms(block: &[f32]) -> f32 {
    (block.iter().map(|v| v * v).sum::<f32>() / block.len() as f32).sqrt()
}

/// Runs the node like the capture thread does, on another thread.
fn process(mut node: Box<dyn PluginNode>, blocks: usize) -> (Box<dyn PluginNode>, f32) {
    std::thread::spawn(move || {
        let mut level = 0.0;
        for _ in 0..blocks {
            let mut block = vec![0.5f32; MAX_BLOCK_FRAMES * 2];
            node.process(&mut block);
            level = rms(&block);
        }
        (node, level)
    })
    .join()
    .expect("processing does not panic")
}

#[tokio::test]
async fn the_gain_fixture_processes_live_and_follows_parameter_edits() {
    let Ok(path) = std::env::var("YAP_VST3_FIXTURE") else {
        eprintln!("YAP_VST3_FIXTURE not set; skipping");
        return;
    };
    let _serial = HOST_TEST.lock().await;
    let (host, _events) = start();
    let loaded = host
        .load(plugin("fixture", &path, FIXTURE_CLASS))
        .await
        .expect("fixture loads");
    assert!(loaded.has_controller);
    assert!(loaded.parameter_count >= 1);

    let node = host.node("fixture", 48_000).await.expect("node at 48 kHz");
    let (node, unity) = process(node, 4);
    assert!(
        (unity - 0.5).abs() < 1e-5,
        "default gain passes audio: {unity}"
    );

    // A new node cannot be made while the audio path still holds one.
    assert!(host.node("fixture", 48_000).await.is_err());

    let text = host.set_parameter("fixture", 0, 0.25).await.expect("set");
    assert!(!text.is_empty());
    let (node, quarter) = process(node, 4);
    assert!(
        (quarter - 0.125).abs() < 1e-5,
        "the edit reached the processor: {quarter}"
    );
    let parameters = host.parameters("fixture").await.expect("parameters");
    assert!((parameters[0].value - 0.25).abs() < 1e-9);

    // The fixture keeps no state of its own; a fresh instance still loads,
    // and the audio node can be rebuilt at another rate.
    let states = host.states().await;
    assert!(states.contains_key("fixture"));
    drop(node);
    host.unload("fixture");
    host.load(plugin("again", &path, FIXTURE_CLASS))
        .await
        .expect("a second instance loads");
    let node = host.node("again", 192_000).await.expect("node at 192 kHz");
    let (node, level) = process(node, 2);
    assert!(
        (level - 0.5).abs() < 1e-5,
        "a fresh instance is at unity: {level}"
    );
    drop(node);
    host.shutdown().await;
}
/// Values of every parameter that can be changed.
async fn writable(host: &PluginHost, id: &str) -> Vec<(u32, f64)> {
    let parameters = host.parameters(id).await.expect("parameters");
    let writable = parameters.iter().filter(|p| !p.read_only);
    writable.map(|p| (p.id, p.value)).collect()
}

fn assert_same(what: &str, actual: &[(u32, f64)], expected: &[(u32, f64)]) {
    assert_eq!(actual.len(), expected.len(), "{what}");
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.0, expected.0, "{what}");
        let difference = (actual.1 - expected.1).abs();
        assert!(
            difference < 1e-4,
            "{what}: parameter {} is {} instead of {}",
            actual.0,
            actual.1,
            expected.1
        );
    }
}

#[tokio::test]
async fn a_reused_instance_carries_nothing_over_from_its_last_use() {
    let Ok(spec) = std::env::var("YAP_VST3_REUSE") else {
        eprintln!("YAP_VST3_REUSE not set; skipping");
        return;
    };
    let _serial = HOST_TEST.lock().await;
    for entry in spec.split(';').filter(|entry| !entry.is_empty()) {
        let (path, class) = entry.split_once('|').expect("PATH|CLASSID");
        let (host, _events) = start();
        host.load(plugin("first", path, class))
            .await
            .expect("loads");
        let defaults = writable(&host, "first").await;
        let parameters = host.parameters("first").await.expect("parameters");
        let automatable: Vec<u32> = parameters
            .iter()
            .filter(|p| p.can_automate && !p.read_only && !p.bypass && p.step_count == 0)
            .map(|p| p.id)
            .collect();
        assert!(!automatable.is_empty(), "{path}: nothing to change");

        // A preset: some parameters changed, and processed so they take effect.
        for id in automatable.iter().step_by(2).take(12) {
            host.set_parameter("first", *id, 0.8).await.expect("set");
        }
        let node = host.node("first", 48_000).await.expect("node");
        let (node, _) = process(node, 8);
        drop(node);
        let (state, controller_state) = host.states().await.remove("first").unwrap();

        // Make it different from both the defaults and the preset.
        for id in automatable.iter().skip(1).step_by(3).take(12) {
            host.set_parameter("first", *id, 0.3).await.expect("set");
        }
        let node = host.node("first", 48_000).await.expect("node");
        let (node, _) = process(node, 8);
        drop(node);

        host.unload("first");
        host.load(plugin("second", path, class))
            .await
            .expect("loads");
        assert_same(
            &format!("{path}, no saved state"),
            &writable(&host, "second").await,
            &defaults,
        );

        host.unload("second");
        let saved = PluginRef {
            state,
            controller_state,
            ..plugin("third", path, class)
        };
        host.load(saved.clone()).await.expect("loads");
        let reused = writable(&host, "third").await;
        // Plugins may round what they save, so a new instance is the reference.
        let (fresh, _fresh_events) = start();
        fresh.load(saved).await.expect("loads");
        let expected = writable(&fresh, "third").await;
        fresh.shutdown().await;
        assert_same(&format!("{path}, saved state"), &reused, &expected);
        let node = host.node("third", 48_000).await.expect("node");
        let (node, level) = process(node, 8);
        assert!(level.is_finite());
        drop(node);
        host.shutdown().await;
    }
}

#[tokio::test]
async fn an_installed_plugin_loads_lists_parameters_and_opens_its_editor() {
    let Ok(spec) = std::env::var("YAP_VST3_EDITOR") else {
        eprintln!("YAP_VST3_EDITOR not set; skipping");
        return;
    };
    let _serial = HOST_TEST.lock().await;
    let (path, class) = spec.split_once('|').expect("PATH|CLASSID");
    let (host, mut events) = start();
    let loaded = host
        .load(plugin("editor", path, class))
        .await
        .expect("plugin loads");
    let parameters = host.parameters("editor").await.expect("parameters");
    assert_eq!(parameters.len() as i32, loaded.parameter_count);
    let node = host.node("editor", 48_000).await.expect("node");
    let (node, level) = process(node, 8);
    assert!(level.is_finite());

    host.open_editor("editor").await.expect("editor opens");
    // Opening again brings the same window forward.
    host.open_editor("editor").await.expect("editor reopens");
    let opened = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let line = events.recv().await.expect("events");
            if line.contains("plugins.editor") && line.contains("\"open\":true") {
                break;
            }
        }
    })
    .await;
    assert!(opened.is_ok(), "an editor event was published");
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    assert!(host.close_editor("editor").await.expect("close"));
    assert!(!host.close_editor("editor").await.expect("close again"));

    // Change a continuous parameter, save state, and restore it into a new instance.
    let target = parameters
        .iter()
        .find(|p| p.can_automate && !p.read_only && !p.hidden && !p.bypass && p.step_count == 0)
        .expect("a continuous, writable parameter");
    let wanted = if target.value > 0.5 { 0.2 } else { 0.8 };
    host.set_parameter("editor", target.id, wanted)
        .await
        .expect("set parameter");
    // Let the processor see the edit before the component state is read.
    let (node, _) = process(node, 4);
    let states = host.states().await;
    let (state, controller_state) = states["editor"].clone();
    assert!(state.is_some(), "component state is readable");
    drop(node);
    host.unload("editor");
    let mut restored = plugin("restored", path, class);
    restored.state = state;
    restored.controller_state = controller_state;
    host.load(restored).await.expect("restored instance loads");
    let value = host
        .parameters("restored")
        .await
        .expect("parameters")
        .into_iter()
        .find(|p| p.id == target.id)
        .expect("same parameter")
        .value;
    assert!(
        (value - wanted).abs() < 0.01,
        "'{}' restored to {value}, wanted {wanted}",
        target.title
    );
    host.shutdown().await;
}

/// Feeds a stereo block whose sides differ, so a mono input must mix them.
fn process_stereo(mut node: Box<dyn PluginNode>, blocks: usize) -> (Box<dyn PluginNode>, Vec<f32>) {
    std::thread::spawn(move || {
        let mut block = Vec::new();
        for index in 0..blocks {
            block = (0..MAX_BLOCK_FRAMES)
                .flat_map(|frame| {
                    let t = (index * MAX_BLOCK_FRAMES + frame) as f32 / 48_000.0;
                    let tone = 0.2 * (std::f32::consts::TAU * 440.0 * t).sin();
                    [tone, 0.5 * tone]
                })
                .collect();
            node.process(&mut block);
        }
        (node, block)
    })
    .join()
    .expect("processing does not panic")
}

#[tokio::test]
async fn mono_plugins_are_wired_to_both_sides() {
    let Ok(spec) = std::env::var("YAP_VST3_MONO") else {
        eprintln!("YAP_VST3_MONO not set; skipping");
        return;
    };
    let _serial = HOST_TEST.lock().await;
    let (host, _events) = start();
    for (index, entry) in spec.split(';').filter(|e| !e.trim().is_empty()).enumerate() {
        let mut parts = entry.trim().split('|');
        let (path, class, layout) = (
            parts.next().expect("PATH"),
            parts.next().expect("CLASSID"),
            parts.next().expect("LAYOUT"),
        );
        let id = format!("mono{index}");
        let loaded = host
            .load(plugin(&id, path, class))
            .await
            .unwrap_or_else(|error| panic!("{entry} loads: {error}"));
        let expected_outputs = match layout {
            "mono" => 1,
            "mono-stereo" => 2,
            other => panic!("unknown layout {other}"),
        };
        assert_eq!(
            (loaded.layout.inputs, loaded.layout.outputs),
            (1, expected_outputs),
            "{entry}"
        );
        let node = host.node(&id, 48_000).await.expect("node at 48 kHz");
        // Long enough to get past start-up latency (Reel ADT reports ~2000).
        let (node, block) = process_stereo(node, 64);
        assert!(
            block.iter().all(|v| v.is_finite()),
            "{entry}: finite output"
        );
        let (left, right): (Vec<f32>, Vec<f32>) = block
            .as_chunks::<2>()
            .0
            .iter()
            .map(|f| (f[0], f[1]))
            .unzip();
        assert!(
            rms(&left) > 1e-4 || rms(&right) > 1e-4,
            "{entry}: sound comes out"
        );
        if expected_outputs == 1 {
            assert_eq!(left, right, "{entry}: a mono output plays on both sides");
        }
        drop(node);
        host.unload(&id);
    }
    host.shutdown().await;
}
