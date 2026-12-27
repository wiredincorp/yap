//! Tools for what yap's window keeps: the soundboard, hotkeys, themes and
//! looks, the plugin list and the chains that come with yap.

use std::collections::BTreeMap;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Context, Nothing, PresetName, Reply, YapServer, matches, reply};
use crate::chain::{Proposal, parse, view, view_effect};
use crate::dialog::plain;
use crate::reverse::Step;
use crate::window::{Section, Window};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Search {
    /// Words in the name.
    search: Option<String>,
    /// At most this many, up to 200. Usually 50.
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SoundId {
    /// From list_sounds.
    sound_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditSound {
    /// From list_sounds.
    sound_id: String,
    /// 1 to 48 characters.
    #[serde(default)]
    name: Option<String>,
    /// Red, Orange, Yellow, Green, Teal, Blue, Purple, Pink or None.
    #[serde(default)]
    color: Option<String>,
    /// From 0 to 2, where 1 is unchanged.
    #[serde(default)]
    volume: Option<f64>,
    /// Where it starts playing, in milliseconds of the whole sound. Nothing is cut off for good.
    #[serde(default)]
    start_ms: Option<f64>,
    /// Where it stops playing.
    #[serde(default)]
    end_ms: Option<f64>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ArrangeSounds {
    /// Every soundId once, in the order wanted. Without it they are sorted by colour.
    order: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoardVolume {
    /// From 0 to 2, where 1 is unchanged.
    volume: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetHotkey {
    /// An action from list_hotkeys, or "pad:" and a soundId.
    action: String,
    /// Such as "Ctrl+Alt+M" or "F9". Without it, the hotkey is taken away.
    #[serde(default)]
    keys: Option<String>,
}

/// What is left out stays. The choices for each are in get_appearance.
#[derive(Debug, Default, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Appearance {
    /// Light, Dark or System.
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    /// What shows through the window.
    #[serde(skip_serializing_if = "Option::is_none")]
    background: Option<String>,
    /// A colour like #1A2B3C for yap's own theme.
    #[serde(skip_serializing_if = "Option::is_none")]
    tint: Option<String>,
    /// How much of the tint there is, from 0 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    tint_percent: Option<f64>,
    /// How large everything is.
    #[serde(skip_serializing_if = "Option::is_none")]
    scale_percent: Option<u32>,
    /// How close together lists are.
    #[serde(skip_serializing_if = "Option::is_none")]
    lists: Option<String>,
    /// How the level meters are drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mixer_layout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mixer_size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mixer_place: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mixer_levels: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    soundboard_view: Option<String>,
    /// Whether the pages Mixer and Soundboard are shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pages: Option<BTreeMap<String, bool>>,
    /// Which parts the bar at the bottom has.
    #[serde(skip_serializing_if = "Option::is_none")]
    footer: Option<BTreeMap<String, bool>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UseTheme {
    /// From get_appearance.
    theme_id: String,
    /// For the light or the dark mode. Only yap's own theme "yap" has both.
    light: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateTheme {
    /// 1 to 48 characters.
    name: String,
    light: bool,
    /// Colours like #1A2B3C, or #1A2B3C80 to let some through, by the names in get_appearance. What is left out is yap's own.
    colors: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarkPlugin {
    /// The key from list_plugin_shelf.
    plugin_key: String,
    #[serde(default)]
    favorite: Option<bool>,
    /// true leaves it out of "Add effect". It stays installed.
    #[serde(default)]
    hidden: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
pub enum Page {
    Mic,
    Headphones,
    Mixer,
    Soundboard,
    Appearance,
    Audio,
    Hotkeys,
    Plugins,
    About,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShowPage {
    page: Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    /// Add sounds to the soundboard
    Sounds,
    /// A picture for the sound named by `of`
    Picture,
    /// Import themes
    Themes,
    /// Import presets
    Presets,
    /// Save the preset named by `of` somewhere
    ExportPreset,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskForFiles {
    what: Choice,
    /// The soundId a picture is for, or the name of the preset to export.
    #[serde(default)]
    of: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StarterName {
    /// From list_starters.
    name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EqText {
    /// The text of an AutoEq "Parametric EQ" or "Graphic EQ" setup.
    text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenamePreset {
    name: String,
    /// 1 to 64 characters, and not taken.
    new_name: String,
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

fn percent(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0) * 100.0
}

/// A change to the window, before anyone was asked about it.
struct Wanted<'a> {
    tool: &'a str,
    what: String,
    details: Vec<String>,
    section: Section,
    /// `window.state` as it was when the change was thought up.
    state: &'a Value,
    changes: Value,
}

impl YapServer {
    fn window(&self) -> Window {
        Window::of(&self.engine)
    }

    async fn change_window(&self, context: &Context, w: Wanted<'_>) -> Result<Value, String> {
        let granted = self.permit(context, w.tool, &w.what, w.details).await?;
        let _one = self.changing.lock().await;
        let base = &w.state[w.section.id()]["revision"];
        let result = self.window().change(w.section, base, &w.changes).await;
        self.log(
            context,
            w.tool,
            &w.what,
            json!({ "granted": granted, "error": result.as_ref().err() }),
        );
        let done = result?;
        let back = done["undo"].clone();
        let undoable = back.as_array().is_some_and(|b| !b.is_empty());
        if undoable {
            self.with(|work| {
                work.undos.push(Step::Window {
                    section: w.section,
                    after: done["revision"].clone(),
                    back,
                    what: w.what,
                });
            });
        }
        Ok(json!({ "done": true, "made": done["made"], "canBeUndone": undoable }))
    }

    async fn sound(&self, id: &str) -> Result<(Value, Value), String> {
        let state = self.window().state().await?;
        let sound = list(&state["sounds"], "sounds")
            .find(|s| s["id"] == json!(id))
            .cloned()
            .ok_or("there is no such sound; see list_sounds")?;
        Ok((state, sound))
    }

    async fn starters(&self) -> Result<Vec<Value>, String> {
        let mut all = self.window().call("window.starters", Value::Null).await?;
        serde_json::from_value(all["starters"].take()).map_err(|e| e.to_string())
    }

    /// The window lists presets too. It may be closed, which is fine.
    pub(super) async fn tell_presets(&self, from: Option<&str>, to: Option<&str>) {
        let change = json!([{ "do": "presetsChanged", "from": from, "to": to }]);
        let _ = self
            .window()
            .change(Section::Moment, &Value::Null, &change)
            .await;
    }

    async fn preset_names(&self) -> Result<Vec<String>, String> {
        let mut found = self.engine.call("presets.list", Value::Null).await?;
        serde_json::from_value(found["names"].take()).map_err(|e| e.to_string())
    }

    /// Writes a preset again under another name. The document goes from the
    /// engine to the engine; nobody gets to see it.
    async fn copy_preset(&self, from: &str, to: &str) -> Result<(), String> {
        let taken = self.preset_names().await?;
        if !taken.iter().any(|n| n == from) {
            return Err("there is no such preset; see list_presets".into());
        }
        let same = from.to_lowercase() == to.to_lowercase();
        if !same && taken.iter().any(|n| n.to_lowercase() == to.to_lowercase()) {
            return Err("there is a preset of that name already".into());
        }
        let file = self
            .engine
            .call("presets.export", json!({ "name": from }))
            .await?;
        let mut document: Value = serde_json::from_str(file["json"].as_str().unwrap_or_default())
            .map_err(|e| e.to_string())?;
        document["name"] = json!(to);
        self.engine
            .call("presets.import", json!({ "json": document.to_string() }))
            .await?;
        if self.preset_names().await?.iter().any(|n| n == to) {
            Ok(())
        } else {
            Err("yap did not keep the new preset; the old one is as it was".into())
        }
    }
}

fn preset_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err("a preset's name has 1 to 64 characters".into());
    }
    Ok(name.to_owned())
}

#[tool_router(router = window_tools, vis = "pub(super)")]
impl YapServer {
    #[tool(
        description = "The soundboard: every sound with its length, trim, volume, colour and hotkey, and which play now. Needs yap's window open."
    )]
    async fn list_sounds(&self, Parameters(p): Parameters<Search>) -> Reply {
        let state = self.window().state().await?;
        let limit = p.limit.unwrap_or(50).clamp(1, 200);
        let mut found = Vec::new();
        for sound in list(&state["sounds"], "sounds") {
            if !matches(
                p.search.as_deref(),
                sound["name"].as_str().unwrap_or_default(),
            ) {
                continue;
            }
            let action = json!(format!("pad:{}", sound["id"].as_str().unwrap_or_default()));
            let mut sound = sound.clone();
            sound["hotkey"] = list(&state["hotkeys"], "hotkeys")
                .find(|h| h["action"] == action)
                .map_or(Value::Null, |h| h["keys"].clone());
            found.push(sound);
        }
        let sounds = &state["sounds"];
        reply(json!({
            "found": found.len(), "sounds": &found[..limit.min(found.len())], "volume": sounds["volume"],
            "most": sounds["most"], "playing": state["playing"], "audioRunning": state["audioRunning"],
        }))
    }

    #[tool(
        description = "Changes a sound's name, colour, volume or the part that plays, once the user agrees. Can be undone."
    )]
    async fn edit_sound(&self, Parameters(p): Parameters<EditSound>, context: Context) -> Reply {
        let (state, sound) = self.sound(&p.sound_id).await?;
        let mut change = json!({ "do": "editSound", "id": p.sound_id });
        let mut details = Vec::new();
        if let Some(name) = &p.name {
            change["name"] = json!(name);
            details.push(format!("Name: \"{}\"", plain(name, 48)));
        }
        if let Some(color) = &p.color {
            change["color"] = json!(color);
            details.push(format!("Colour: {}", plain(color, 12)));
        }
        if let Some(volume) = p.volume {
            change["volume"] = json!(volume);
            let was = percent(&sound["volume"]);
            details.push(format!("Volume from {was:.0} % to {:.0} %", volume * 100.0));
        }
        if p.start_ms.is_some() || p.end_ms.is_some() {
            let seconds = |given: Option<f64>, key: &str| {
                given.or(sound[key].as_f64()).unwrap_or(0.0) / 1000.0
            };
            change["startMs"] = json!(p.start_ms);
            change["endMs"] = json!(p.end_ms);
            details.push(format!(
                "Plays from {:.2} s to {:.2} s",
                seconds(p.start_ms, "startMs"),
                seconds(p.end_ms, "endMs")
            ));
        }
        if details.is_empty() {
            return Err("say what to change".into());
        }
        let what = format!(
            "change the sound \"{}\"",
            plain(sound["name"].as_str().unwrap_or("?"), 48)
        );
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "edit_sound",
                    what,
                    details,
                    section: Section::Sounds,
                    state: &state,
                    changes: json!([change]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Makes another sound from the same track, to trim to another part, once the user agrees. Gives its soundId as \"made\"."
    )]
    async fn duplicate_sound(&self, Parameters(p): Parameters<SoundId>, context: Context) -> Reply {
        let (state, sound) = self.sound(&p.sound_id).await?;
        let what = format!(
            "make another sound from \"{}\"",
            plain(sound["name"].as_str().unwrap_or("?"), 48)
        );
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "duplicate_sound",
                    what,
                    details: vec![],
                    section: Section::Sounds,
                    state: &state,
                    changes: json!([{ "do": "duplicateSound", "id": p.sound_id }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Puts the sounds in the order given, or sorts them by colour, once the user agrees. Can be undone."
    )]
    async fn arrange_sounds(
        &self,
        Parameters(p): Parameters<ArrangeSounds>,
        context: Context,
    ) -> Reply {
        let state = self.window().state().await?;
        let (what, change) = match p.order {
            Some(ids) => (
                "put your sounds in another order",
                json!({ "do": "orderSounds", "ids": ids }),
            ),
            None => ("sort your sounds by colour", json!({ "do": "sortSounds" })),
        };
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "arrange_sounds",
                    what: what.into(),
                    details: vec![],
                    section: Section::Sounds,
                    state: &state,
                    changes: json!([change]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Sets how loud the whole soundboard is, once the user agrees. Can be undone."
    )]
    async fn set_soundboard_volume(
        &self,
        Parameters(p): Parameters<BoardVolume>,
        context: Context,
    ) -> Reply {
        let state = self.window().state().await?;
        let was = percent(&state["sounds"]["volume"]);
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "set_soundboard_volume",
                    what: "set the volume of your soundboard".into(),
                    details: vec![format!("From {was:.0} % to {:.0} %", p.volume * 100.0)],
                    section: Section::Sounds,
                    state: &state,
                    changes: json!([{ "do": "boardVolume", "volume": p.volume }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Plays a sound of the soundboard, once the user agrees. Others on a call hear it too."
    )]
    async fn play_sound(&self, Parameters(p): Parameters<SoundId>, context: Context) -> Reply {
        let (state, sound) = self.sound(&p.sound_id).await?;
        if state["audioRunning"] != json!(true) {
            return Err("yap's audio is stopped, so no sound can play".into());
        }
        let what = format!(
            "play the sound \"{}\"",
            plain(sound["name"].as_str().unwrap_or("?"), 48)
        );
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "play_sound",
                    what,
                    details: vec!["Everyone who hears your microphone hears it.".into()],
                    section: Section::Moment,
                    state: &state,
                    changes: json!([{ "do": "playSound", "id": p.sound_id }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Deletes a sound for good, with its file in yap's folder, once the user agrees."
    )]
    async fn delete_sound(&self, Parameters(p): Parameters<SoundId>, context: Context) -> Reply {
        let (state, sound) = self.sound(&p.sound_id).await?;
        let what = format!(
            "delete the sound \"{}\"",
            plain(sound["name"].as_str().unwrap_or("?"), 48)
        );
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "delete_sound",
                    what,
                    details: vec!["It can't be brought back.".into()],
                    section: Section::Sounds,
                    state: &state,
                    changes: json!([{ "do": "removeSound", "id": p.sound_id }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Opens a file window of yap in which the user chooses sounds, a picture, themes or presets to import, or where to export a preset. You learn neither the files nor their paths. Look at the list again afterwards."
    )]
    async fn ask_for_files(
        &self,
        Parameters(p): Parameters<AskForFiles>,
        context: Context,
    ) -> Reply {
        let state = self.window().state().await?;
        let what = match p.what {
            Choice::Sounds => "ask you for sounds to add",
            Choice::Picture => "ask you for a picture for a sound",
            Choice::Themes => "ask you for themes to import",
            Choice::Presets => "ask you for presets to import",
            Choice::ExportPreset => "ask you where to save a preset",
        };
        let id = match p.what {
            Choice::Sounds => "sounds",
            Choice::Picture => "picture",
            Choice::Themes => "themes",
            Choice::Presets => "presets",
            Choice::ExportPreset => "exportPreset",
        };
        let done = self
            .change_window(
                &context,
                Wanted {
                    tool: "ask_for_files",
                    what: what.into(),
                    details: vec!["You choose the files yourself, in yap.".into()],
                    section: Section::Moment,
                    state: &state,
                    changes: json!([{ "do": "choose", "what": id, "of": p.of }]),
                },
            )
            .await?;
        reply(json!({ "opened": done["done"], "note": "The user is choosing in yap now." }))
    }

    #[tool(
        description = "What can have a global hotkey, which keys each has, and which of those another program has taken."
    )]
    async fn list_hotkeys(&self, _: Parameters<Nothing>) -> Reply {
        let mut state = self.window().state().await?;
        reply(state["hotkeys"].take())
    }

    #[tool(
        description = "Gives an action or a sound a global hotkey, or takes it away, once the user agrees. Keys another action had move here. Can be undone."
    )]
    async fn set_hotkey(&self, Parameters(p): Parameters<SetHotkey>, context: Context) -> Reply {
        let state = self.window().state().await?;
        let title = list(&state["hotkeys"], "hotkeys")
            .find(|h| h["action"] == json!(p.action))
            .and_then(|h| h["title"].as_str())
            .or_else(|| {
                let id = p.action.strip_prefix("pad:")?;
                list(&state["sounds"], "sounds").find(|s| s["id"] == id)?["name"].as_str()
            })
            .ok_or("there is no such action; see list_hotkeys and list_sounds")?;
        let mut details = Vec::new();
        let what = match &p.keys {
            Some(keys) => {
                // The same keys, in whatever order they are named.
                let tight = |s: &str| {
                    let s = s
                        .to_lowercase()
                        .replace("control", "ctrl")
                        .replace("windows", "win");
                    let mut parts: Vec<String> =
                        s.split('+').map(|p| p.trim().to_owned()).collect();
                    parts.sort_unstable();
                    parts
                };
                let had = list(&state["hotkeys"], "hotkeys").find(|h| {
                    h["action"] != json!(p.action)
                        && h["keys"].as_str().is_some_and(|k| tight(k) == tight(keys))
                });
                if let Some(had) = had {
                    details.push(format!(
                        "\"{}\" loses these keys.",
                        plain(had["title"].as_str().unwrap_or("?"), 48)
                    ));
                }
                details.push("They work in every program while yap runs.".into());
                format!(
                    "give \"{}\" the hotkey {}",
                    plain(title, 48),
                    plain(keys, 30)
                )
            }
            None => format!("take the hotkey of \"{}\" away", plain(title, 48)),
        };
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "set_hotkey",
                    what,
                    details,
                    section: Section::Hotkeys,
                    state: &state,
                    changes: json!([{ "do": "setHotkeys", "keys": { p.action: p.keys } }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "How yap looks: mode, themes and their IDs, the colours now, size, pages, mixer and footer, with the choices there are for each."
    )]
    async fn get_appearance(&self, _: Parameters<Nothing>) -> Reply {
        let mut state = self.window().state().await?;
        let mut looks = state["looks"].take();
        looks["page"] = state["page"].take();
        reply(looks)
    }

    #[tool(
        description = "Changes how yap looks, all of what is given or nothing, once the user agrees. Can be undone."
    )]
    async fn set_appearance(
        &self,
        Parameters(p): Parameters<Appearance>,
        context: Context,
    ) -> Reply {
        let state = self.window().state().await?;
        let mut change = json!(p);
        let was = &state["looks"]["look"];
        let word = |v: &Value| match v {
            Value::String(s) => plain(s, 40),
            Value::Object(o) => o
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{} {}",
                        plain(k, 20),
                        if *v == json!(true) { "on" } else { "off" }
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
            v => v.to_string(),
        };
        let names = [
            ("mode", "Mode"),
            ("background", "Background"),
            ("tint", "Tint"),
            ("tintPercent", "Strength of the tint, %"),
            ("scalePercent", "Size, %"),
            ("lists", "Lists"),
            ("levels", "Level meters"),
            ("mixerLayout", "Mixer layout"),
            ("mixerSize", "Mixer size"),
            ("mixerPlace", "Mixer place"),
            ("mixerLevels", "Mixer levels"),
            ("soundboardView", "Soundboard"),
            ("pages", "Pages"),
            ("footer", "Footer"),
        ];
        let details: Vec<String> = names
            .iter()
            .filter(|(key, _)| !change[*key].is_null())
            .map(|(key, name)| match &change[*key] {
                Value::Object(_) => format!("{name}: {}", word(&change[*key])),
                value => format!("{name}: from {} to {}", word(&was[*key]), word(value)),
            })
            .collect();
        if details.is_empty() {
            return Err("say what to change; get_appearance has the choices".into());
        }
        change["do"] = json!("look");
        self.change_window(
            &context,
            Wanted {
                tool: "set_appearance",
                what: "change how yap looks".into(),
                details,
                section: Section::Looks,
                state: &state,
                changes: json!([change]),
            },
        )
        .await?;
        let mut now = self.window().state().await?;
        reply(json!({ "now": now["looks"]["look"].take(), "canBeUndone": true }))
    }

    #[tool(description = "Uses one of the themes yap has, once the user agrees. Can be undone.")]
    async fn use_theme(&self, Parameters(p): Parameters<UseTheme>, context: Context) -> Reply {
        let state = self.window().state().await?;
        let theme = list(&state["looks"], "themes")
            .find(|t| t["id"] == json!(p.theme_id))
            .and_then(|t| t["name"].as_str());
        let name = match theme {
            Some(name) => plain(name, 48),
            None if p.theme_id == "yap" => "yap".into(),
            None => return Err("there is no such theme; see get_appearance".into()),
        };
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "use_theme",
                    what: format!("use the theme \"{name}\""),
                    details: vec![],
                    section: Section::Looks,
                    state: &state,
                    changes: json!([{ "do": "useTheme", "id": p.theme_id, "light": p.light }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Makes a theme from colours and uses it, once the user agrees. Text that could not be read is refused. An undo removes it again. Gives its themeId as \"made\"."
    )]
    async fn create_theme(
        &self,
        Parameters(p): Parameters<CreateTheme>,
        context: Context,
    ) -> Reply {
        let state = self.window().state().await?;
        let what = format!("make and use the theme \"{}\"", plain(&p.name, 48));
        let details = vec![format!(
            "{} of its colours, for the {} mode",
            p.colors.len(),
            if p.light { "light" } else { "dark" }
        )];
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "create_theme",
                    what,
                    details,
                    section: Section::Looks,
                    state: &state,
                    changes: json!([{ "do": "makeTheme", "name": p.name, "light": p.light, "colors": p.colors }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Installed plugins as yap's \"Add effect\" has them, and which are favourites or left out, with the keys mark_plugin takes."
    )]
    async fn list_plugin_shelf(&self, Parameters(p): Parameters<Search>) -> Reply {
        let state = self.window().state().await?;
        let shelf = &state["plugins"];
        let on = |list_name: &str, key: &Value| list(shelf, list_name).any(|k| k == key);
        let found: Vec<Value> = list(shelf, "known")
            .filter(|plugin| {
                let words = [&plugin["name"], &plugin["vendor"]].map(|w| w.as_str().unwrap_or(""));
                matches(p.search.as_deref(), &words.join(" "))
            })
            .map(|plugin| {
                let mut out = plugin.clone();
                out["favorite"] = json!(on("favorites", &plugin["key"]));
                out["hidden"] = json!(on("hidden", &plugin["key"]));
                out
            })
            .collect();
        let limit = p.limit.unwrap_or(50).clamp(1, 200).min(found.len());
        reply(json!({ "found": found.len(), "plugins": &found[..limit] }))
    }

    #[tool(
        description = "Makes a plugin a favourite, or leaves it out of \"Add effect\", once the user agrees. One ends the other. Can be undone."
    )]
    async fn mark_plugin(&self, Parameters(p): Parameters<MarkPlugin>, context: Context) -> Reply {
        let state = self.window().state().await?;
        let plugin = list(&state["plugins"], "known")
            .find(|k| k["key"] == json!(p.plugin_key))
            .ok_or("there is no such plugin; see list_plugin_shelf")?;
        let mut details = Vec::new();
        if let Some(on) = p.favorite {
            details.push(if on { "A favourite" } else { "No favourite" }.into());
        }
        if let Some(on) = p.hidden {
            details.push(
                if on {
                    "Left out of \"Add effect\""
                } else {
                    "Offered in \"Add effect\""
                }
                .into(),
            );
        }
        if details.is_empty() || p.favorite == Some(true) && p.hidden == Some(true) {
            return Err("give favorite or hidden; it can't be both".into());
        }
        let what = format!(
            "change how yap lists {}",
            plain(plugin["name"].as_str().unwrap_or("a plugin"), 60)
        );
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "mark_plugin",
                    what,
                    details,
                    section: Section::Plugins,
                    state: &state,
                    changes: json!([{ "do": "plugin", "key": p.plugin_key,
                        "favorite": p.favorite, "hidden": p.hidden }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "Shows a page of yap or of its settings to the user, once they agree. Doesn't bring the window to the front."
    )]
    async fn show_page(&self, Parameters(p): Parameters<ShowPage>, context: Context) -> Reply {
        let state = self.window().state().await?;
        let page = format!("{:?}", p.page);
        reply(
            self.change_window(
                &context,
                Wanted {
                    tool: "show_page",
                    what: format!("show you the page {page}"),
                    details: vec![],
                    section: Section::Moment,
                    state: &state,
                    changes: json!([{ "do": "show", "page": page }]),
                },
            )
            .await?,
        )
    }

    #[tool(
        description = "The chains that come with yap, by name, with their effects. propose_starter makes a proposal of one."
    )]
    async fn list_starters(&self, _: Parameters<Nothing>) -> Reply {
        let mut out = Vec::new();
        for starter in self.starters().await? {
            let chain = view(&parse(&starter["chain"])?);
            let effects: Vec<&Value> = list(&chain, "effects").map(|e| &e["effect"]).collect();
            out.push(json!({
                "name": starter["name"], "about": starter["about"], "kind": starter["kind"], "effects": effects,
            }));
        }
        reply(json!({ "starters": out }))
    }

    #[tool(
        description = "Makes a proposal of a chain that comes with yap. Changes nothing yet: preview_chain and apply_chain come next. It takes the place of all effects there are now."
    )]
    async fn propose_starter(&self, Parameters(p): Parameters<StarterName>) -> Reply {
        let starter = self
            .starters()
            .await?
            .into_iter()
            .find(|s| {
                s["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&p.name))
            })
            .ok_or("there is no such chain; see list_starters")?;
        let chain = parse(&starter["chain"])?;
        chain.validate()?;
        let last = chain.effects.last().map(|e| e.kind);
        if last != Some(micchain_core::chain::EffectKind::Limiter) {
            return Err("that one has no limiter at its end, so it is left to the user".into());
        }
        let (base, why) = (self.chain().await?, vec![None; chain.effects.len()]);
        let note = format!(
            "yap's own chain \"{}\"",
            starter["name"].as_str().unwrap_or("?")
        );
        let proposal = self.keep(Proposal::fresh(base, chain, why, note, vec![]));
        reply(proposal.view())
    }

    #[tool(
        description = "Reads the text of an AutoEq headphone setup the user pasted into an EQ effect. Use the result in set_headphone_effects or propose_chain. Changes nothing."
    )]
    async fn read_eq_text(&self, Parameters(p): Parameters<EqText>) -> Reply {
        if p.text.len() > 60_000 {
            return Err("that is too long for an EQ setup".into());
        }
        let read = self
            .window()
            .call("window.readEq", json!({ "text": p.text }))
            .await?;
        let effect: micchain_core::chain::EffectConfig =
            serde_json::from_value(read["effect"].clone()).map_err(|e| e.to_string())?;
        // Just what an effect of a proposal takes.
        let seen = view_effect(&effect);
        let mut out = Map::new();
        for key in ["effect", "settings", "bands"] {
            out.insert(key.into(), seen[key].clone());
        }
        reply(json!({ "effect": out, "filtersLeftOut": read["skipped"] }))
    }

    #[tool(description = "Gives a saved preset another name, once the user agrees.")]
    async fn rename_preset(
        &self,
        Parameters(p): Parameters<RenamePreset>,
        context: Context,
    ) -> Reply {
        let to = preset_name(&p.new_name)?;
        let what = format!(
            "rename the preset \"{}\" to \"{}\"",
            plain(&p.name, 64),
            plain(&to, 64)
        );
        let granted = self
            .permit(&context, "rename_preset", &what, vec![])
            .await?;
        let _one = self.changing.lock().await;
        let same = p.name.to_lowercase() == to.to_lowercase();
        let result = async {
            self.copy_preset(&p.name, &to).await?;
            if !same {
                self.engine
                    .call("presets.delete", json!({ "name": p.name }))
                    .await?;
            }
            Ok::<_, String>(())
        }
        .await;
        self.log(
            &context,
            "rename_preset",
            &what,
            json!({ "granted": granted, "error": result.as_ref().err() }),
        );
        result?;
        self.tell_presets(Some(&p.name), Some(&to)).await;
        reply(json!({ "name": to, "was": p.name }))
    }

    #[tool(description = "Makes a copy of a saved preset, once the user agrees.")]
    async fn duplicate_preset(
        &self,
        Parameters(p): Parameters<PresetName>,
        context: Context,
    ) -> Reply {
        let what = format!("copy the preset \"{}\"", plain(&p.name, 64));
        let granted = self
            .permit(&context, "duplicate_preset", &what, vec![])
            .await?;
        let _one = self.changing.lock().await;
        let taken = self.preset_names().await?;
        let base: String = p.name.chars().take(58).collect();
        let to = (2..=100)
            .map(|n| format!("{base} {n}"))
            .find(|n| !taken.iter().any(|t| t.to_lowercase() == n.to_lowercase()))
            .ok_or("there are too many copies of it")?;
        let result = self.copy_preset(&p.name, &to).await;
        self.log(
            &context,
            "duplicate_preset",
            &what,
            json!({ "granted": granted, "error": result.as_ref().err() }),
        );
        result?;
        self.tell_presets(None, None).await;
        reply(json!({ "made": to }))
    }
}
