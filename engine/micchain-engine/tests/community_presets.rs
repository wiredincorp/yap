//! What passes for a community preset must be a preset the engine takes:
//! two validators that disagree would let someone's upload fail on other PCs.

use micchain_engine::presets;
use serde_json::{Value, json};
use yap_community::demo;
use yap_community::package::Package;
use yap_community::service::{Method, Request};

const NOW: u64 = 1_800_000_000_000;

fn demo_packages() -> Vec<Package> {
    let mut service = demo::service(NOW);
    (1..=demo::COUNT as u64)
        .map(|id| {
            let request = Request::new(Method::Get, format!("/v1/presets/p{id}"));
            // A second apart, or the demo's own limit would stop this.
            let answer = service.handle(&request, NOW + id * 1000);
            let value: Value = answer.read().unwrap();
            Package::from_value(value["package"].clone()).unwrap()
        })
        .collect()
}

fn check(package: &Package) {
    let everything = |_: &_| Some(r"C:\Program Files\Common Files\VST3\A.vst3".to_owned());
    let (all, missing) = package.to_preset(&package.preset_name(), everything);
    assert!(missing.is_empty());
    let (none, _) = package.to_preset(&package.preset_name(), |_| None);
    for preset in [all, none] {
        if let Err(problem) = presets::parse(&preset.to_string()) {
            panic!("{problem}: {preset}");
        }
    }
}

#[test]
fn the_engine_takes_every_demo_preset() {
    demo_packages().iter().for_each(check);
}

/// Every number in `value`, by its path.
fn numbers(value: &Value, path: &str, found: &mut Vec<String>) {
    match value {
        Value::Number(_) => found.push(path.to_owned()),
        Value::Array(list) => {
            for (index, value) in list.iter().enumerate() {
                numbers(value, &format!("{path}/{index}"), found);
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                numbers(value, &format!("{path}/{key}"), found);
            }
        }
        _ => {}
    }
}

/// Whatever number is put anywhere in the effects, the two agree: what the
/// package accepts the engine does too.
#[test]
fn the_engine_takes_whatever_number_a_package_may_have() {
    const VALUES: [f64; 24] = [
        -1e9, -200.0, -100.0, -90.0, -60.0, -48.0, -24.0, -12.0, -1.0, -0.001, 0.0, 0.001, 0.05,
        0.1, 0.5, 1.0, 4.0, 12.0, 24.0, 100.0, 300.0, 5000.0, 20_000.0, 1e9,
    ];
    let (mut accepted, mut refused) = (0, 0);
    // The ones by hand have every kind of effect.
    for package in demo_packages().iter().take(24) {
        let effects = json!(package.effects);
        let mut paths = Vec::new();
        numbers(&effects, "", &mut paths);
        for path in paths {
            for value in VALUES {
                let mut effects = effects.clone();
                *effects.pointer_mut(&path).unwrap() = json!(value);
                let mut package = package.clone();
                package.effects = effects.as_array().unwrap().clone();
                if package.check_effects().is_ok() {
                    accepted += 1;
                    check(&package);
                } else {
                    refused += 1;
                }
            }
        }
    }
    assert!(accepted > 1000 && refused > 1000, "{accepted} {refused}");
}
