//! `docs/mcp/coverage.json` against the code it is about, so that it can't
//! forget something new or claim a tool there isn't.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;
use yap_mcp::server::TOOLS;

fn read(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn listed(coverage: &Value, key: &str) -> BTreeSet<String> {
    coverage["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c[key].as_array().into_iter().flatten())
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

/// `"area.verb"` where the engine's server matches on it.
fn engine_methods() -> BTreeSet<String> {
    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic());
    read("engine/micchain-engine/src/server.rs")
        .lines()
        .filter(|line| line.contains("=>") || line.trim_start().starts_with(['"', '|']))
        .flat_map(|line| {
            line.split('"')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|s| {
            s.split_once('.')
                .is_some_and(|(a, b)| word(a) && word(b) && a.as_bytes()[0].is_ascii_lowercase())
        })
        .collect()
}

/// The variants of the app's `Action`, which every menu item and most
/// buttons go through.
fn app_actions() -> BTreeSet<String> {
    let source = read("ui-gpui/src/menu.rs");
    let start = source.find("enum Action {").expect("the app has actions");
    source[start..]
        .lines()
        .skip(1)
        .take_while(|line| !line.starts_with('}'))
        .filter(|line| {
            line.starts_with("    ") && line.as_bytes().get(4).is_some_and(u8::is_ascii_uppercase)
        })
        .map(|line| {
            line.trim()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect()
        })
        .collect()
}

#[test]
fn everything_yap_does_is_in_the_matrix() {
    let coverage: Value = serde_json::from_str(&read("docs/mcp/coverage.json")).unwrap();
    let (methods, actions) = (engine_methods(), app_actions());
    assert!(
        methods.len() > 50 && actions.len() > 80,
        "{} methods, {} actions",
        methods.len(),
        actions.len()
    );
    let missing: Vec<_> = methods
        .difference(&listed(&coverage, "engineMethods"))
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "engine methods not in the matrix: {missing:?}"
    );
    let missing: Vec<_> = actions
        .difference(&listed(&coverage, "appActions"))
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "app actions not in the matrix: {missing:?}"
    );
    let gone: Vec<_> = listed(&coverage, "appActions")
        .difference(&actions)
        .cloned()
        .collect();
    assert!(gone.is_empty(), "the app has no such actions: {gone:?}");
}

#[test]
fn the_matrix_claims_just_the_tools_there_are() {
    let coverage: Value = serde_json::from_str(&read("docs/mcp/coverage.json")).unwrap();
    let tools: BTreeSet<String> = TOOLS.iter().map(|t| t.0.to_owned()).collect();
    assert_eq!(listed(&coverage, "tools"), tools);
    for c in coverage["capabilities"].as_array().unwrap() {
        let has = c["tools"].as_array().is_some_and(|t| !t.is_empty());
        let status = c["status"].as_str().unwrap();
        assert!(coverage["statuses"].get(status).is_some(), "{c}");
        assert_eq!(has, ["done", "partial"].contains(&status), "{c}");
        assert!(
            status == "done" || c["note"].is_string() || status == "engineReady",
            "{c}"
        );
    }
}
