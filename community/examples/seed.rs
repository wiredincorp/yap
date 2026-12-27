//! Prints the demo's presets as SQL for a local database of community-api.
//! They are made up, and go through the same checks as real ones.

use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use yap_community::{demo, rules};

fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn main() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let known = demo::known_plugins();
    let presets = demo::entries(now.as_millis() as u64);
    let people: BTreeSet<&str> = presets.iter().map(|p| p.0.creator.as_str()).collect();
    let number = |name: &str| people.iter().position(|p| *p == name).unwrap() + 1;
    // Some of the made-up ones are the same chain; a service takes only the first.
    let mut taken = BTreeSet::new();
    let presets = presets
        .iter()
        .filter(|preset| taken.insert(preset.0.fingerprint()));
    println!("PRAGMA foreign_keys = ON;\nBEGIN;");
    for name in &people {
        let id = number(name);
        println!(
            "INSERT INTO accounts (id, workos_user, handle, created_at) VALUES ({id}, 'demo {id}', {}, 0);",
            text(name)
        );
    }
    for (index, (package, adds, updated)) in presets.enumerate() {
        let id = 1000 + index;
        let creator = package.creator.as_str();
        let about = rules::examine(&package.to_text(), creator).expect("a preset that is fine");
        let field = |key: &str| match &about[key] {
            Value::String(value) => text(value),
            value => text(&value.to_string()),
        };
        println!(
            "INSERT INTO presets VALUES ({id}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'live', '', 0, {adds}, 1, {}, {updated}, {updated});",
            number(creator),
            text(creator),
            field("title"),
            field("titleKey"),
            field("about"),
            field("license"),
            field("tags"),
            field("effects"),
            field("tone"),
            about["plugins"].as_array().unwrap().len(),
            field("fingerprint"),
        );
        println!("INSERT INTO packages VALUES ({id}, {});", field("package"));
        for tag in &package.tags {
            println!("INSERT INTO preset_tags VALUES ({}, {id});", text(tag));
        }
        let mut words = vec![
            package.title.clone(),
            creator.to_owned(),
            package.about.clone(),
            package.tags.join(" "),
            package.kinds().join(" "),
        ];
        for (position, plugin) in package.plugins().iter().enumerate() {
            println!(
                "INSERT INTO preset_plugins VALUES ({id}, {position}, {}, {}, {}, {});",
                text(&plugin.class_id.to_uppercase()),
                text(&plugin.name),
                text(&plugin.vendor),
                text(&plugin.version)
            );
            let known = known.iter().find(|k| k.class_id == plugin.class_id);
            let shown = known.unwrap_or(plugin);
            words.push(format!("{} {}", shown.name, shown.vendor));
        }
        println!(
            "INSERT INTO preset_search (rowid, title, words) VALUES ({id}, {}, {});",
            text(&rules::words(&package.title).join(" ")),
            text(&rules::words(&words.join(" ")).join(" "))
        );
    }
    println!("COMMIT;");
}
