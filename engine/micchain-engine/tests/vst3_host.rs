//! Live VST3 hosting against real plugin binaries. Third-party binaries are
//! never committed, so these tests run only when pointed at one:
//!
//! * `YAP_VST3_FIXTURE` — the locally built vst3-rs gain example
//!   (`tools/verify-vst3-fixture.ps1` builds it). Checks processing and that a
//!   parameter edit reaches the audio node.
//! * `YAP_VST3_EDITOR` — `PATH|CLASSID` of an installed effect with an editor.
//!   Checks load, parameters, state round trip and the native editor window.
//!
//! Without them the tests pass trivially and say so.

use std::sync::Arc;

use micchain_core::chain::{MAX_BLOCK_FRAMES, PluginNode, PluginRef};
use micchain_engine::host::PluginHost;
use tokio::sync::broadcast;

const FIXTURE_CLASS: &str = "5222336E2254004AAA69301AF318797D";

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
#[tokio::test]
async fn an_installed_plugin_loads_lists_parameters_and_opens_its_editor() {
    let Ok(spec) = std::env::var("YAP_VST3_EDITOR") else {
        eprintln!("YAP_VST3_EDITOR not set; skipping");
        return;
    };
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
