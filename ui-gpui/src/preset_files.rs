//! Saving, renaming, copying, importing and exporting the user's presets.
//! The engine keeps them; a file is the same JSON document it keeps.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Context, PathPromptOptions};
use serde_json::{Value, json};

use crate::app::YapApp;
use crate::store::{PluginEntry, read_data};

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

/// The document with only plugins from `own`, the user's plugin list, and the
/// names of those left out. A plugin is a program: a preset from someone else
/// may ask for one the user has, wherever it is on this PC, but never say which
/// file to run.
fn with_own_plugins(document: &str, own: &[PluginEntry]) -> Option<(String, Vec<String>)> {
    let mut value: Value = serde_json::from_str(document.trim_start_matches('\u{feff}')).ok()?;
    let effects = value.get_mut("chain")?.get_mut("effects")?.as_array_mut()?;
    let mut missing = Vec::new();
    effects.retain_mut(|effect| {
        let Some(plugin) = effect.get_mut("plugin").filter(|p| !p.is_null()) else {
            return true;
        };
        let text = |key: &str| plugin[key].as_str().unwrap_or_default();
        let (path, class) = (text("path"), text("classId"));
        let same =
            |entry: &&PluginEntry| !class.is_empty() && entry.class_id.eq_ignore_ascii_case(class);
        let found = own
            .iter()
            .filter(same)
            .find(|entry| entry.path.eq_ignore_ascii_case(path))
            .or_else(|| own.iter().find(same));
        if let Some(entry) = found {
            plugin["path"] = json!(entry.path);
            return true;
        }
        let name: String = text("name").trim().chars().take(60).collect();
        missing.push(if name.is_empty() {
            "a plugin".into()
        } else {
            name
        });
        false
    });
    Some((value.to_string(), missing))
}

/// `name`, or "name 2" and so on when that is taken.
fn free_name(name: &str, taken: &[String]) -> String {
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
        let answer = self.engine.call_async(method, params);
        let wait = cx
            .background_executor()
            .spawn(async move { answer.recv_timeout(Duration::from_secs(20)) });
        cx.spawn(async move |this, cx| {
            let result = wait.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(value)) => then(this, value, cx),
                    Ok(Err(error)) => this.say(error),
                    Err(_) => this.say("The engine did not answer."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn take_preset_names(&mut self, value: &Value) {
        if let Ok(names) = serde_json::from_value(value["names"].clone()) {
            self.presets = names;
        }
    }

    fn use_preset_name(&mut self, name: Option<String>) {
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
        let own: Vec<PluginEntry> = read_data("plugin-scan.json").unwrap_or_default();
        for path in paths {
            let document = std::fs::read_to_string(path).unwrap_or_default();
            let Some(name) = name_in(&document).map(|name| free_name(name.trim(), &taken)) else {
                self.say(format!("{} isn't a yap preset.", file_name(path)));
                continue;
            };
            let Some((document, missing)) =
                with_name(&document, &name).and_then(|text| with_own_plugins(&text, &own))
            else {
                self.say(format!("{} isn't a yap preset.", file_name(path)));
                continue;
            };
            taken.push(name.clone());
            self.ask_engine(
                "presets.import",
                json!({ "json": document }),
                cx,
                move |this, value, _| {
                    this.take_preset_names(&value);
                    this.say(if missing.is_empty() {
                        format!("Imported “{name}”. Pick it from the presets to use it.")
                    } else {
                        format!(
                            "Imported “{name}” without {}: not in your plugins. Scan for plugins, then import it again.",
                            missing.join(", ")
                        )
                    });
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
    fn an_imported_preset_runs_only_plugins_the_user_has() {
        let class = "0123456789ABCDEF0123456789ABCDEF";
        let entry = |path: &str, class: &str| PluginEntry {
            path: path.into(),
            class_id: class.into(),
            name: "Mine".into(),
            vendor: String::new(),
            sub_categories: String::new(),
        };
        let own = [
            entry(r"C:\VST3\Mine.vst3", class),
            entry(r"D:\VST3\Mine.vst3", class),
        ];
        let import = |plugin: Value| {
            let document = json!({ "version": 1, "name": "Voice", "chain": {
                "bypassed": false,
                "effects": [{ "kind": "gain" }, { "kind": "plugin", "plugin": plugin }],
            }});
            let (text, missing) = with_own_plugins(&document.to_string(), &own).unwrap();
            let value: Value = serde_json::from_str(&text).unwrap();
            (value["chain"]["effects"].clone(), missing)
        };
        // One the user has is used from where it is here, with its settings.
        let elsewhere = r"\\server\share\Mine.vst3";
        let (effects, missing) = import(json!({
            "path": elsewhere, "classId": class.to_lowercase(), "name": "Mine", "state": "AB+/",
        }));
        assert_eq!(effects[1]["plugin"]["path"], r"C:\VST3\Mine.vst3");
        assert_eq!(effects[1]["plugin"]["state"], "AB+/");
        assert!(missing.is_empty());
        // The very same file stays.
        let (effects, _) = import(json!({ "path": r"d:\vst3\mine.VST3", "classId": class }));
        assert_eq!(effects[1]["plugin"]["path"], r"D:\VST3\Mine.vst3");
        // Any other file is left out, even one with the path of a plugin here.
        for path in [elsewhere, r"C:\VST3\Mine.vst3", r"C:\Downloads\a.png"] {
            let (effects, missing) = import(json!({
                "path": path, "classId": "F".repeat(32), "name": "Theirs",
            }));
            assert_eq!(effects.as_array().unwrap().len(), 1);
            assert_eq!(missing, ["Theirs"]);
        }
        let (effects, missing) = import(json!({ "path": elsewhere }));
        assert_eq!(effects.as_array().unwrap().len(), 1);
        assert_eq!(missing, ["a plugin"]);
        assert!(with_own_plugins(r#"{"name":"x","chain":{}}"#, &own).is_none());
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let taken = ["Voice".to_owned(), "voice 2".to_owned()];
        assert_eq!(free_name("Night", &taken), "Night");
        assert_eq!(free_name("voice", &taken), "voice 3");
    }
}
