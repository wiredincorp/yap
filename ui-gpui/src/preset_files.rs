//! Saving, renaming, copying, importing and exporting the user's presets.
//! The engine keeps them; a file is the same JSON document it keeps.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Context, PathPromptOptions};
use serde_json::{Value, json};

use crate::app::YapApp;

/// The name inside a preset's document.
fn name_in(document: &str) -> Option<String> {
    let value: Value = serde_json::from_str(document.trim_start_matches('\u{feff}')).ok()?;
    value.get("chain")?;
    Some(value.get("name")?.as_str()?.to_owned())
}

fn with_name(document: &str, name: &str) -> Option<String> {
    let mut value: Value = serde_json::from_str(document.trim_start_matches('\u{feff}')).ok()?;
    *value.get_mut("name")? = json!(name);
    Some(value.to_string())
}

/// `name`, or "name 2" and so on when that is taken.
pub fn free_name(name: &str, taken: &[String]) -> String {
    let is_free = |name: &str| {
        !taken
            .iter()
            .any(|t| t.to_lowercase() == name.to_lowercase())
    };
    std::iter::once(name.to_owned())
        .chain((2..).map(|n| format!("{name} {n}")))
        .find(|name| is_free(name))
        .expect("numbers do not run out")
}

/// Where the file dialogs open.
pub fn documents() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
    let documents = home.join("Documents");
    if documents.is_dir() { documents } else { home }
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl YapApp {
    /// Calls the engine and runs `then` with its answer.
    pub fn ask_engine(
        &self,
        method: &str,
        params: Value,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
    ) {
        self.ask_engine_or(method, params, cx, |this, answer, cx| match answer {
            Ok(value) => then(this, value, cx),
            Err(error) => this.say(error),
        });
    }

    /// Calls the engine and runs `then` with its answer or what went wrong.
    pub fn ask_engine_or(
        &self,
        method: &str,
        params: Value,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Value, String>, &mut Context<Self>) + 'static,
    ) {
        let answer = self.engine.call_async(method, params);
        let wait = cx
            .background_executor()
            .spawn(async move { answer.recv_timeout(Duration::from_secs(20)) });
        cx.spawn(async move |this, cx| {
            let result = wait.await;
            let _ = this.update(cx, |this, cx| {
                let silent = |_| Err("The engine did not answer.".into());
                then(this, result.unwrap_or_else(silent), cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn take_preset_names(&mut self, value: &Value) {
        if let Ok(names) = serde_json::from_value(value["names"].clone()) {
            self.presets = names;
        }
    }

    pub fn use_preset_name(&mut self, name: Option<String>) {
        self.prefs.set("Preset", json!(name));
        self.preset = name;
    }

    pub fn save_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let saved = name.to_owned();
        self.ask_engine(
            "presets.save",
            json!({ "name": name }),
            cx,
            move |this, value, _| {
                this.take_preset_names(&value);
                this.say(format!("Saved “{saved}”"));
                this.use_preset_name(Some(saved));
            },
        );
    }

    /// Writes a copy of the preset under another name.
    fn copy_preset(
        &mut self,
        from: &str,
        to: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.ask_engine(
            "presets.export",
            json!({ "name": from }),
            cx,
            move |this, value, cx| {
                let Some(copy) = value["json"].as_str().and_then(|text| with_name(text, &to))
                else {
                    return this.say("Couldn't read that preset.");
                };
                this.ask_engine(
                    "presets.import",
                    json!({ "json": copy }),
                    cx,
                    |this, value, cx| {
                        this.take_preset_names(&value);
                        then(this, cx);
                    },
                );
            },
        );
    }

    pub fn rename_preset(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        let same = from.to_lowercase() == to.to_lowercase();
        if !same && free_name(to, &self.presets) != to {
            return self.say(format!("You already have a preset called “{to}”."));
        }
        let (old, new) = (from.to_owned(), to.to_owned());
        self.copy_preset(from, to.to_owned(), cx, move |this, cx| {
            if this.preset.as_ref() == Some(&old) {
                this.use_preset_name(Some(new.clone()));
            }
            this.say(format!("Renamed to “{new}”"));
            // A change of case alone already replaced the old one.
            if !same {
                this.ask_engine(
                    "presets.delete",
                    json!({ "name": old }),
                    cx,
                    |this, value, _| this.take_preset_names(&value),
                );
            }
        });
    }

    pub fn duplicate_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let copy = free_name(name, &self.presets);
        let made = copy.clone();
        self.copy_preset(name, copy, cx, move |this, _| {
            this.say(format!("Made “{made}”"));
        });
    }

    pub fn import_preset(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.import_preset_files(&paths, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Adds presets from files. One that has a name already in use gets a
    /// number, so an import never replaces anything.
    pub fn import_preset_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let mut taken = self.presets.clone();
        for path in paths {
            let document = std::fs::read_to_string(path).unwrap_or_default();
            if self.community_from.is_some() && crate::community::is_package(&document) {
                // From someone else: it is looked at first.
                self.open_package(std::slice::from_ref(path));
                continue;
            }
            let Some(name) = name_in(&document).map(|name| free_name(name.trim(), &taken)) else {
                self.say(format!("{} isn't a yap preset.", file_name(path)));
                continue;
            };
            let Some(document) = with_name(&document, &name) else {
                continue;
            };
            taken.push(name.clone());
            self.ask_engine(
                "presets.import",
                json!({ "json": document }),
                cx,
                move |this, value, _| {
                    this.take_preset_names(&value);
                    this.say(format!(
                        "Imported “{name}”. Pick it from the presets to use it."
                    ));
                },
            );
        }
    }

    pub fn export_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.to_owned();
        let file = format!("{name}.json");
        self.ask_engine(
            "presets.export",
            json!({ "name": name }),
            cx,
            move |_, value, cx| {
                let Some(document) = value["json"].as_str().map(str::to_owned) else {
                    return;
                };
                let answer = cx.prompt_for_new_path(&documents(), Some(&file));
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(mut path))) = answer.await else {
                        return;
                    };
                    if path.extension().is_none() {
                        path.set_extension("json");
                    }
                    let written = std::fs::write(&path, document);
                    let _ = this.update(cx, |this, cx| {
                        this.say(match written {
                            Ok(()) => format!("Exported to {}", file_name(&path)),
                            Err(error) => format!("Couldn't write {}: {error}", file_name(&path)),
                        });
                        cx.notify();
                    });
                })
                .detach();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_gets_a_new_name_and_keeps_its_chain() {
        let document = r#"{"version":1,"name":"Voice","chain":{"bypassed":false,"effects":[]}}"#;
        let renamed = with_name(document, "Night").unwrap();
        assert_eq!(name_in(&renamed).as_deref(), Some("Night"));
        assert!(renamed.contains(r#""effects":[]"#) && renamed.contains(r#""version":1"#));
        assert_eq!(name_in(r#"{"name":"Not a preset"}"#), None);
        assert_eq!(name_in("nonsense"), None);
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let taken = ["Voice".to_owned(), "voice 2".to_owned()];
        assert_eq!(free_name("Night", &taken), "Night");
        assert_eq!(free_name("voice", &taken), "voice 3");
    }
}
