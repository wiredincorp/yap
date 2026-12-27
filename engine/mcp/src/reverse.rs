//! Undo for what is not the microphone's chain: settings of the engine and
//! of yap's window. Each remembers what was there and what the change made of
//! it, so that an undo never silently takes back what the user did since.

use serde_json::{Map, Value, json};

use crate::apply::{self, Undo};
use crate::chain::{parse, revision};
use crate::engine::Engine;
use crate::window::{Section, Window};

/// Which settings of the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Audio,
    Headphones,
    Channel(String),
    Mix(String),
}

#[derive(Debug, Clone)]
pub enum Step {
    Chain(Undo),
    Settings {
        place: Place,
        was: Map<String, Value>,
        now: Map<String, Value>,
        what: String,
    },
    Window {
        section: Section,
        after: Value,
        back: Value,
        what: String,
    },
}

impl Place {
    /// All settings there, as the engine has them.
    pub async fn look(&self, engine: &Engine) -> Result<Value, String> {
        let one = |list: &Value, id: &str| {
            list.as_array()
                .into_iter()
                .flatten()
                .find(|c| c["id"] == json!(id))
                .cloned()
        };
        match self {
            Self::Audio => Ok(engine.state().await?["settings"].take()),
            Self::Headphones => Ok(engine.state().await?["settings"]["headphones"].take()),
            Self::Channel(id) => {
                let mixer = engine.call("channels.list", Value::Null).await?;
                one(&mixer["channels"], id)
                    .ok_or_else(|| "there is no such channel; see get_mixer".into())
            }
            Self::Mix(id) => {
                let mixer = engine.call("channels.list", Value::Null).await?;
                one(&mixer["mixes"], id).ok_or_else(|| "there is no such mix; see get_mixer".into())
            }
        }
    }

    pub async fn put(&self, engine: &Engine, patch: &Map<String, Value>) -> Result<(), String> {
        let mut patch = patch.clone();
        match self {
            Self::Audio => engine.call("audio.configure", json!(patch)).await?,
            Self::Headphones => match patch.remove("chain") {
                Some(chain) => engine.call("headphones.setChain", chain).await?,
                None => engine.call("headphones.configure", json!(patch)).await?,
            },
            Self::Channel(id) => {
                patch.insert("id".into(), json!(id));
                engine.call("channels.set", json!(patch)).await?
            }
            Self::Mix(id) => {
                patch.insert("id".into(), json!(id));
                engine.call("mixes.set", json!(patch)).await?
            }
        };
        Ok(())
    }
}

/// The settings `like` names, as they are in `all`.
pub fn part(all: &Value, like: &Map<String, Value>) -> Map<String, Value> {
    like.iter()
        .map(|(key, value)| {
            let now = &all[key];
            // Of the levels in a mix, only the ones that were set.
            let now = match (value.as_object(), key == "levels") {
                (Some(levels), true) => json!(part(now, levels)),
                _ => now.clone(),
            };
            (key.clone(), now)
        })
        .collect()
}

/// A mix leaves out channels it has nothing of.
fn level_or_none(mut patch: Map<String, Value>) -> Map<String, Value> {
    if let Some(levels) = patch.get_mut("levels").and_then(Value::as_object_mut) {
        for level in levels.values_mut().filter(|l| l.is_null()) {
            *level = json!(0.0);
        }
    }
    patch
}

fn same(a: &Map<String, Value>, b: &Map<String, Value>) -> bool {
    let word = |value: &Value| parse(value).map(|c| revision(&c));
    a.iter().all(|(key, a)| match b.get(key) {
        Some(b) if key == "chain" => word(a) == word(b),
        Some(b) => a == b,
        None => false,
    })
}

impl Step {
    pub fn what(&self) -> &str {
        match self {
            Self::Chain(undo) => &undo.what,
            Self::Settings { what, .. } | Self::Window { what, .. } => what,
        }
    }

    /// Changes settings, and gives the way back.
    pub async fn settings(
        engine: &Engine,
        place: Place,
        patch: &Map<String, Value>,
        what: &str,
    ) -> Result<Self, String> {
        let was = level_or_none(part(&place.look(engine).await?, patch));
        place.put(engine, patch).await?;
        // Read back, since the engine may round or limit it.
        let now = part(&place.look(engine).await?, patch);
        Ok(Self::Settings {
            place,
            was,
            now,
            what: what.into(),
        })
    }

    /// Whether it is all still as this change left it.
    pub async fn untouched(&self, engine: &Engine) -> Result<bool, String> {
        match self {
            Self::Chain(undo) => apply::untouched(engine, undo).await,
            Self::Settings { place, now, .. } => {
                Ok(same(now, &part(&place.look(engine).await?, now)))
            }
            Self::Window { section, after, .. } => {
                let state = Window::of(engine).state().await?;
                Ok(state[section.id()]["revision"] == *after)
            }
        }
    }

    pub async fn back(&self, engine: &Engine) -> Result<(), String> {
        match self {
            Self::Chain(undo) => apply::undo(engine, undo).await,
            Self::Settings { place, was, .. } => place.put(engine, was).await,
            Self::Window { section, back, .. } => {
                let window = Window::of(engine);
                // The user agreed to it if it isn't what the change left.
                let base = window.state().await?[section.id()]["revision"].take();
                window.change(*section, &base, back).await.map(|_| ())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn only_what_was_set_counts() {
        let all = json!({ "level": 0.5, "name": "x", "levels": { "apps": 0.2, "b": 1.0 } });
        let set = map(json!({ "level": 1, "levels": { "apps": 1, "new": 1 } }));
        let was = part(&all, &set);
        assert_eq!(
            json!(was),
            json!({ "level": 0.5, "levels": { "apps": 0.2, "new": null } })
        );
        assert_eq!(level_or_none(was)["levels"]["new"], json!(0.0));
        let now = map(json!({ "level": 0.5 }));
        assert!(same(&now, &map(json!({ "level": 0.5, "name": "y" }))));
        assert!(!same(&now, &map(json!({ "level": 0.6 }))) && !same(&now, &Map::new()));
    }

    #[test]
    fn a_chain_is_compared_without_plugin_state() {
        let plugin = |state: Value| {
            map(
                json!({ "chain": { "bypassed": false, "effects": [{ "kind": "plugin", "plugin":
                { "id": "a", "path": "x", "classId": "c", "name": "n", "vendor": "v", "state": state } }] } }),
            )
        };
        assert!(same(&plugin(json!("AAAA")), &plugin(Value::Null)));
        let empty = map(json!({ "chain": { "bypassed": false, "effects": [] } }));
        assert!(!same(&plugin(Value::Null), &empty));
    }
}
