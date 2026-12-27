//! What other programs of the user may ask of this window, over
//! [`crate::window_pipe`]. Each change goes through the same functions as the
//! buttons, names the revision it was thought up for, and gives back what
//! undoes it. Files are never named here: importing opens yap's own window
//! for the user to choose in.

use std::collections::BTreeMap;

use gpui::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{MainTab, SettingsTab, YapApp};
use crate::autoeq;
use crate::footer::Module;
use crate::hotkeys::{self, ACTIONS};
use crate::levels::LevelStyle;
use crate::mixer::{LAYOUTS, LEVELS, MixerView, PLACES};
use crate::presets::{STARTERS, VOCAL_CHAINS, starter, vocal_chain};
use crate::scale::{DENSITIES, SCALES};
use crate::soundboard::VIEWS;
use crate::store::{MAX_SOUNDS, PAD_COLORS};
use crate::strips::StripSize;
use crate::theme::BackdropKind;
use crate::themes::{LAYERS, Layer, OWN, contrast, from_file, over, parse_color, write_color};

/// Told in `window.hello`. Raised when an old yap-mcp could go wrong.
const PROTOCOL: u32 = 2;
const MODES: [&str; 3] = ["Light", "Dark", "System"];
const LONGEST_NAME: usize = 48;
const SHORTEST_SOUND_MS: f64 = 50.0;

/// What a revision is of. A change to one leaves the others alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Section {
    Sounds,
    Hotkeys,
    Looks,
    Plugins,
    /// Nothing that lasts: a page shown, a window opened, a sound played.
    Moment,
}

/// Everything that can be asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "do",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Do {
    EditSound {
        id: String,
        name: Option<String>,
        /// One of [`PAD_COLORS`], or "None".
        color: Option<String>,
        volume: Option<f64>,
        start_ms: Option<f64>,
        end_ms: Option<f64>,
    },
    DuplicateSound {
        id: String,
    },
    RemoveSound {
        id: String,
    },
    SortSounds,
    /// Every sound there is, in the order wanted.
    OrderSounds {
        ids: Vec<String>,
    },
    BoardVolume {
        volume: f64,
    },
    SetHotkeys {
        keys: BTreeMap<String, Option<String>>,
    },
    Look(Box<Look>),
    UseTheme {
        id: String,
        light: bool,
    },
    MakeTheme {
        name: String,
        light: bool,
        colors: BTreeMap<String, String>,
    },
    RemoveTheme {
        id: String,
    },
    Plugin {
        key: String,
        favorite: Option<bool>,
        hidden: Option<bool>,
    },
    PlaySound {
        id: String,
    },
    Show {
        page: String,
    },
    /// Opens a file window of yap's own, for the user.
    Choose {
        what: Choice,
        /// The sound a picture is for, or the preset to export.
        of: Option<String>,
    },
    /// The engine's presets changed without this window.
    PresetsChanged {
        from: Option<String>,
        to: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    Sounds,
    Picture,
    Themes,
    Presets,
    ExportPreset,
}

/// How yap looks; what is left out stays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Look {
    mode: Option<String>,
    background: Option<String>,
    tint: Option<String>,
    tint_percent: Option<f64>,
    scale_percent: Option<u32>,
    lists: Option<String>,
    levels: Option<String>,
    mixer_layout: Option<String>,
    mixer_size: Option<String>,
    mixer_place: Option<String>,
    mixer_levels: Option<String>,
    soundboard_view: Option<String>,
    pages: Option<BTreeMap<String, bool>>,
    footer: Option<BTreeMap<String, bool>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    section: Section,
    /// The revision it is for. Not needed for [`Section::Moment`].
    base: Option<String>,
    changes: Vec<Do>,
}

impl Do {
    fn section(&self) -> Section {
        match self {
            Self::EditSound { .. }
            | Self::DuplicateSound { .. }
            | Self::RemoveSound { .. }
            | Self::SortSounds
            | Self::OrderSounds { .. }
            | Self::BoardVolume { .. } => Section::Sounds,
            Self::SetHotkeys { .. } => Section::Hotkeys,
            Self::Look(_)
            | Self::UseTheme { .. }
            | Self::MakeTheme { .. }
            | Self::RemoveTheme { .. } => Section::Looks,
            Self::Plugin { .. } => Section::Plugins,
            Self::PlaySound { .. }
            | Self::Show { .. }
            | Self::Choose { .. }
            | Self::PresetsChanged { .. } => Section::Moment,
        }
    }
}

fn revision(value: &Value) -> String {
    let digest = Sha256::digest(value.to_string().as_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

fn one_of(word: &str, given: &str, known: &[&'static str]) -> Result<usize, String> {
    known
        .iter()
        .position(|k| k.eq_ignore_ascii_case(given))
        .ok_or_else(|| format!("{word} is one of {}", known.join(", ")))
}

fn check_one(word: &str, given: Option<&String>, known: &[&'static str]) -> Result<(), String> {
    given.map_or(Ok(()), |given| one_of(word, given, known).map(|_| ()))
}

fn tidy(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > LONGEST_NAME || name.chars().any(char::is_control)
    {
        return Err(format!("a name has 1 to {LONGEST_NAME} characters"));
    }
    Ok(name.to_owned())
}

fn mixer_layouts() -> [&'static str; 3] {
    LAYOUTS.map(|(_, name)| name)
}

fn modules() -> [&'static str; 8] {
    Module::ALL.map(Module::name)
}

/// Pages an agent may turn on and off. Turning off Headphones also stops the
/// effects on what the user hears, so that is left to them.
const PAGES: [MainTab; 2] = [MainTab::Mixer, MainTab::Soundboard];

fn check_colors(colors: &BTreeMap<String, String>) -> Result<(), String> {
    for (key, color) in colors {
        if !LAYERS.iter().any(|info| info.key == key) {
            let known: Vec<_> = LAYERS.iter().map(|info| info.key).collect();
            return Err(format!(
                "there is no colour {key:?}; there are {}",
                known.join(", ")
            ));
        }
        if parse_color(color).is_none() {
            return Err(format!("{key} is not a colour like #1A2B3C"));
        }
    }
    Ok(())
}

/// Text nobody can read would leave the user stuck in their own app.
fn check_readable(theme: &crate::themes::Theme) -> Result<(), String> {
    let window = theme.colors.get(Layer::Window) >> 8;
    for (text, on, least) in [
        (Layer::Text, Layer::Window, 4.5),
        (Layer::Text, Layer::Dialog, 4.5),
        (Layer::TextSoft, Layer::Window, 3.0),
        (Layer::OnAccent, Layer::Accent, 3.0),
    ] {
        let under = over(theme.colors.get(on), window);
        let found = contrast(over(theme.colors.get(text), under), under);
        if found < least {
            return Err(format!(
                "{text:?} on {on:?} has a contrast of {found:.1}, and needs {least} to be read"
            ));
        }
    }
    Ok(())
}

impl YapApp {
    /// Answers what came in since the last time. True if anything did.
    pub fn answer_requests(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(requests) = &self.requests else {
            return false;
        };
        let waiting: Vec<_> = requests.try_iter().take(32).collect();
        let any = !waiting.is_empty();
        for request in waiting {
            let answer = self.answer_request(&request.method, request.params, cx);
            let _ = request.answer.send(answer);
        }
        any
    }

    fn answer_request(
        &mut self,
        method: &str,
        params: Value,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        match method {
            "window.hello" => {
                Ok(json!({ "protocol": PROTOCOL, "version": env!("CARGO_PKG_VERSION") }))
            }
            "window.state" => Ok(self.window_state()),
            "window.starters" => Ok(self.starter_list()),
            "window.readEq" => {
                let text = params["text"].as_str().unwrap_or_default();
                let profile = autoeq::parse(text)?;
                Ok(json!({ "skipped": profile.skipped, "effect": autoeq::effect(profile, None) }))
            }
            "window.change" => {
                let change: Change =
                    serde_json::from_value(params).map_err(|error| error.to_string())?;
                self.change_window(&change, cx)
            }
            _ => Err(format!("yap's window does not know {method}")),
        }
    }

    fn starter_list(&self) -> Value {
        let own = STARTERS.iter().enumerate().map(|(index, (name, detail))| {
            json!({ "name": name, "about": detail, "kind": "starter", "chain": starter(index) })
        });
        let vocal = VOCAL_CHAINS.iter().enumerate().map(|(index, chain)| {
            json!({ "name": chain.name, "about": chain.detail, "kind": "vocal", "chain": vocal_chain(index) })
        });
        let shown = if self.has_vocal_pack() { usize::MAX } else { 0 };
        json!({ "starters": own.chain(vocal.take(shown)).collect::<Vec<_>>() })
    }

    /// One section as it is saved, which is also what its revision is of.
    fn section(&self, section: Section) -> Value {
        match section {
            Section::Sounds => {
                let sounds: Vec<Value> = self
                    .board
                    .clips
                    .iter()
                    .map(|clip| {
                        json!({
                            "id": clip.id, "name": clip.name, "durationMs": clip.duration_ms,
                            "startMs": clip.start_ms, "endMs": clip.end(), "volume": clip.volume,
                            "color": clip.color, "hasPicture": clip.image.is_some(),
                        })
                    })
                    .collect();
                json!({ "volume": self.board.volume, "sounds": sounds })
            }
            Section::Hotkeys => {
                let actions = ACTIONS.iter().map(|(action, title, _)| {
                    json!({ "action": action, "title": title, "keys": self.hotkey(action) })
                });
                let sounds = self.board.clips.iter().filter_map(|clip| {
                    let action = hotkeys::pad(&clip.id);
                    let keys = self.hotkey(&action)?;
                    Some(json!({ "action": action, "title": clip.name, "keys": keys }))
                });
                json!({ "hotkeys": actions.chain(sounds).collect::<Vec<_>>() })
            }
            Section::Looks => {
                let (light, dark) = (self.chosen_theme(true), self.chosen_theme(false));
                let themes: Vec<Value> = self
                    .themes
                    .all
                    .iter()
                    .map(|t| json!({ "id": t.id, "name": t.name, "light": t.light, "comesWithYap": t.built_in }))
                    .collect();
                json!({
                    "look": self.look(), "lightTheme": light, "darkTheme": dark, "themes": themes,
                })
            }
            Section::Plugins => json!({
                "favorites": self.library.shelf.favorites, "hidden": self.library.shelf.hidden,
            }),
            Section::Moment => Value::Null,
        }
    }

    fn window_state(&self) -> Value {
        let mut out = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "page": if self.settings_open { self.settings_tab.label() } else { self.tab.label() },
            "settingsOpen": self.settings_open,
            "playing": self.playing.iter().map(|sound| &sound.id).collect::<Vec<_>>(),
            "audioRunning": self.is_running(),
            "sounds": self.section(Section::Sounds), "hotkeys": self.section(Section::Hotkeys),
            "looks": self.section(Section::Looks), "plugins": self.section(Section::Plugins),
        });
        for name in ["sounds", "hotkeys", "looks", "plugins"] {
            out[name]["revision"] = json!(revision(&out[name]));
        }
        out["sounds"]["most"] = json!(MAX_SOUNDS);
        out["sounds"]["importing"] = json!(self.importing);
        out["hotkeys"]["takenByOtherApps"] = json!(self.hotkeys.refused);
        let colors = PAD_COLORS.map(|(name, ..)| name);
        out["sounds"]["colors"] = json!(colors);
        out["looks"]["choices"] = json!({
            "mode": MODES, "background": BackdropKind::ALL.map(BackdropKind::label),
            "scalePercent": SCALES, "lists": DENSITIES, "levels": LevelStyle::ALL.map(LevelStyle::label),
            "mixerLayout": mixer_layouts(), "mixerSize": StripSize::ALL.map(StripSize::label),
            "mixerPlace": PLACES, "mixerLevels": LEVELS.map(|(_, name)| name),
            "soundboardView": VIEWS, "pages": PAGES.map(MainTab::label), "footer": modules(),
            "themeColors": LAYERS.iter().map(|info| (info.key.to_owned(), json!(info.name))).collect::<serde_json::Map<_, _>>(),
        });
        let theme = self.theme();
        out["looks"]["colorsNow"] = LAYERS
            .iter()
            .map(|info| {
                (
                    info.key.to_owned(),
                    json!(write_color(theme.colors.get(info.layer))),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into();
        out["plugins"]["known"] = self
            .library
            .groups
            .iter()
            .map(|group| {
                let entry = group.preferred();
                json!({ "key": group.key, "name": entry.name, "vendor": entry.vendor })
            })
            .collect();
        out
    }

    fn chosen_theme(&self, light: bool) -> String {
        let chosen = self.prefs.text(Self::theme_key(light)).unwrap_or(OWN);
        match self.themes.find(chosen) {
            Some(theme) if theme.light == light => chosen.to_owned(),
            _ => OWN.to_owned(),
        }
    }

    fn look(&self) -> Look {
        let text = |text: &str| Some(text.to_owned());
        let view = self.mixer_view();
        let layout = LAYOUTS.iter().find(|(list, _)| *list == view.0);
        Look {
            mode: text(&self.theme_choice),
            background: text(self.backdrop.label()),
            tint: Some(format!("#{:06X}", self.tint.rgb)),
            tint_percent: Some(f64::from((self.tint.strength * 100.0).round())),
            scale_percent: Some(self.scale_choice()),
            lists: text(
                self.prefs
                    .text("Lists")
                    .filter(|l| DENSITIES.contains(l))
                    .unwrap_or(DENSITIES[0]),
            ),
            levels: text(self.level_style().label()),
            mixer_layout: layout.map(|(_, name)| (*name).to_owned()),
            mixer_size: text(view.1.label()),
            mixer_place: text(PLACES[usize::from(view.2)]),
            mixer_levels: LEVELS
                .iter()
                .find(|(levels, _)| *levels == view.3)
                .map(|(_, name)| (*name).to_owned()),
            soundboard_view: text(VIEWS[self.board_view()]),
            pages: Some(
                PAGES
                    .map(|tab| (tab.label().to_owned(), self.page_on(tab)))
                    .into(),
            ),
            footer: Some(
                Module::ALL
                    .map(|module| (module.name().to_owned(), self.module_shown(module)))
                    .into(),
            ),
        }
    }

    fn change_window(&mut self, change: &Change, cx: &mut Context<Self>) -> Result<Value, String> {
        if change.changes.is_empty() || change.changes.len() > 8 {
            return Err("give 1 to 8 changes".into());
        }
        if change.changes.iter().any(|c| c.section() != change.section) {
            return Err("these changes are not all of that section".into());
        }
        let now = revision(&self.section(change.section));
        if change.section != Section::Moment && change.base.as_deref() != Some(&now) {
            return Err("this was changed in yap meanwhile. Look at it again".into());
        }
        // All of it is checked before any of it is done.
        for change in &change.changes {
            self.check(change)?;
        }
        let mut undo: Vec<Do> = Vec::new();
        let mut made = None;
        for change in &change.changes {
            let (back, new) = self.carry_out(change, cx);
            undo.splice(0..0, back);
            made = new.or(made);
        }
        cx.notify();
        Ok(json!({
            "revision": revision(&self.section(change.section)), "undo": undo, "made": made,
        }))
    }

    fn has_sound(&self, id: &str) -> Result<&crate::store::SoundClip, String> {
        self.board
            .clip(id)
            .ok_or_else(|| "there is no such sound".into())
    }

    fn check(&self, change: &Do) -> Result<(), String> {
        match change {
            Do::EditSound {
                id,
                name,
                color,
                volume,
                start_ms,
                end_ms,
            } => {
                let clip = self.has_sound(id)?;
                name.as_deref().map(tidy).transpose()?;
                if let Some(color) = color.as_deref().filter(|c| *c != "None") {
                    one_of("color", color, &PAD_COLORS.map(|(name, ..)| name))
                        .map_err(|e| format!("{e}, or None"))?;
                }
                if volume.is_some_and(|v| !(0.0..=2.0).contains(&v)) {
                    return Err("volume is from 0 to 2".into());
                }
                let (start, end) = (
                    start_ms.unwrap_or(clip.start_ms),
                    end_ms.unwrap_or(clip.end()),
                );
                let trims = start_ms.is_some() || end_ms.is_some();
                if trims
                    && !(start >= 0.0
                        && end <= clip.duration_ms + 1.0
                        && end - start >= SHORTEST_SOUND_MS)
                {
                    return Err(format!(
                        "it is {:.0} ms long, and at least {SHORTEST_SOUND_MS} ms of it must stay",
                        clip.duration_ms
                    ));
                }
                Ok(())
            }
            Do::DuplicateSound { id } => {
                self.has_sound(id)?;
                if self.board.clips.len() >= MAX_SOUNDS {
                    return Err(format!("the soundboard holds up to {MAX_SOUNDS} sounds"));
                }
                Ok(())
            }
            Do::RemoveSound { id } => self.has_sound(id).map(|_| ()),
            Do::PlaySound { id } => {
                self.has_sound(id)?;
                if !self.is_running() {
                    return Err("yap's audio is stopped, so no sound can play".into());
                }
                Ok(())
            }
            Do::SortSounds => Ok(()),
            Do::OrderSounds { ids } => {
                let mut wanted: Vec<&str> = ids.iter().map(String::as_str).collect();
                let mut have: Vec<&str> = self.board.clips.iter().map(|c| c.id.as_str()).collect();
                wanted.sort_unstable();
                have.sort_unstable();
                if wanted == have {
                    Ok(())
                } else {
                    Err("name every sound once".into())
                }
            }
            Do::BoardVolume { volume } => (0.0..=2.0)
                .contains(volume)
                .then_some(())
                .ok_or_else(|| "volume is from 0 to 2".into()),
            Do::SetHotkeys { keys } => {
                let mut given = Vec::new();
                for (action, keys) in keys {
                    let known = ACTIONS.iter().any(|(name, ..)| name == action)
                        || hotkeys::pad_id(action).is_some_and(|id| self.board.clip(id).is_some());
                    if !known {
                        return Err(format!("nothing has the name {action:?} to give a hotkey"));
                    }
                    if let Some(keys) = keys {
                        given.push(hotkeys::from_text(keys)?);
                    }
                }
                let count = given.len();
                given.sort_unstable();
                given.dedup();
                if given.len() < count {
                    return Err("one hotkey can't do two things".into());
                }
                Ok(())
            }
            Do::Look(look) => self.check_look(look),
            Do::UseTheme { id, light } => {
                if id == OWN || self.themes.find(id).is_some_and(|t| t.light == *light) {
                    Ok(())
                } else {
                    Err("there is no such theme for that mode".into())
                }
            }
            Do::MakeTheme {
                name,
                light,
                colors,
            } => {
                tidy(name)?;
                check_colors(colors)?;
                check_readable(&made_theme(name, *light, colors)?)
            }
            Do::RemoveTheme { id } => match self.themes.find(id) {
                Some(theme) if !theme.built_in => Ok(()),
                _ => Err("there is no such theme of your own".into()),
            },
            Do::Plugin { key, .. } => self
                .library
                .find(key)
                .map(|_| ())
                .ok_or_else(|| "there is no such plugin in yap's list".into()),
            Do::Show { page } => {
                let tab = MainTab::ALL.iter().find(|t| t.label() == page);
                if tab.is_some_and(|tab| !self.page_on(*tab)) {
                    return Err("the user turned that page off".into());
                }
                let settings = SettingsTab::ALL.iter().any(|t| t.label() == page);
                if tab.is_some() || settings {
                    Ok(())
                } else {
                    Err("there is no such page".into())
                }
            }
            Do::Choose { what, of } => match (what, of) {
                (Choice::Picture, Some(id)) => self.has_sound(id).map(|_| ()),
                (Choice::ExportPreset, Some(name)) if self.presets.contains(name) => Ok(()),
                (Choice::Picture | Choice::ExportPreset, _) => {
                    Err("say which sound or preset it is for".into())
                }
                _ => Ok(()),
            },
            Do::PresetsChanged { .. } => Ok(()),
        }
    }

    fn check_look(&self, look: &Look) -> Result<(), String> {
        check_one("mode", look.mode.as_ref(), &MODES)?;
        check_one(
            "background",
            look.background.as_ref(),
            &BackdropKind::ALL.map(BackdropKind::label),
        )?;
        check_one("lists", look.lists.as_ref(), &DENSITIES)?;
        check_one(
            "levels",
            look.levels.as_ref(),
            &LevelStyle::ALL.map(LevelStyle::label),
        )?;
        check_one("mixerLayout", look.mixer_layout.as_ref(), &mixer_layouts())?;
        check_one(
            "mixerSize",
            look.mixer_size.as_ref(),
            &StripSize::ALL.map(StripSize::label),
        )?;
        check_one("mixerPlace", look.mixer_place.as_ref(), &PLACES)?;
        check_one(
            "mixerLevels",
            look.mixer_levels.as_ref(),
            &LEVELS.map(|(_, name)| name),
        )?;
        check_one("soundboardView", look.soundboard_view.as_ref(), &VIEWS)?;
        if look
            .tint
            .as_ref()
            .is_some_and(|t| parse_color(t).is_none_or(|c| c & 0xFF != 0xFF))
        {
            return Err("tint is a colour like #1A2B3C".into());
        }
        if look
            .tint_percent
            .is_some_and(|t| !(0.0..=100.0).contains(&t))
        {
            return Err("tintPercent is from 0 to 100".into());
        }
        if look.scale_percent.is_some_and(|s| !SCALES.contains(&s)) {
            return Err(format!("scalePercent is one of {SCALES:?}"));
        }
        for page in look.pages.iter().flat_map(BTreeMap::keys) {
            if !PAGES.iter().any(|tab| tab.label() == page) {
                return Err("only Mixer and Soundboard can be turned off this way".into());
            }
        }
        if let Some(footer) = &look.footer {
            for name in footer.keys() {
                one_of("a part of the footer", name, &modules())?;
            }
            let shown = |m: &Module| {
                *footer
                    .iter()
                    .find(|(name, _)| m.name().eq_ignore_ascii_case(name))
                    .map_or(&self.module_shown(*m), |(_, on)| on)
            };
            if !Module::ALL.iter().any(shown) {
                return Err("one part of the footer has to stay".into());
            }
        }
        Ok(())
    }

    /// Does a checked change. Gives what undoes it, and the ID of anything new.
    fn carry_out(&mut self, change: &Do, cx: &mut Context<Self>) -> (Vec<Do>, Option<String>) {
        match change {
            Do::EditSound {
                id,
                name,
                color,
                volume,
                start_ms,
                end_ms,
            } => {
                let Some(clip) = self.board.clip_mut(id) else {
                    return (Vec::new(), None);
                };
                let trims = start_ms.is_some() || end_ms.is_some();
                let back = Do::EditSound {
                    id: id.clone(),
                    name: name.as_ref().map(|_| clip.name.clone()),
                    color: color
                        .as_ref()
                        .map(|_| clip.color.clone().unwrap_or_else(|| "None".into())),
                    volume: volume.map(|_| clip.volume),
                    start_ms: trims.then_some(clip.start_ms),
                    end_ms: trims.then_some(clip.end()),
                };
                if let Some(name) = name {
                    clip.name = name.trim().to_owned();
                }
                if let Some(color) = color {
                    let known = PAD_COLORS
                        .iter()
                        .find(|(n, ..)| n.eq_ignore_ascii_case(color));
                    clip.color = known.map(|(name, ..)| (*name).to_owned());
                }
                if let Some(volume) = volume {
                    clip.volume = *volume;
                }
                let end = end_ms.unwrap_or(clip.end());
                if let Some(start) = start_ms {
                    clip.start_ms = *start;
                }
                if trims {
                    clip.end_ms = (end < clip.duration_ms - 1.0).then_some(end);
                }
                self.board.save();
                (vec![back], None)
            }
            Do::DuplicateSound { id } => {
                let made = self.board.duplicate(id).map(|clip| clip.id);
                let back = made.iter().map(|id| Do::RemoveSound { id: id.clone() });
                (back.collect(), made)
            }
            // Its file goes too, so there is no way back.
            Do::RemoveSound { id } => {
                self.delete_sound(id);
                (Vec::new(), None)
            }
            Do::SortSounds | Do::OrderSounds { .. } => {
                let ids = self.board.clips.iter().map(|c| c.id.clone()).collect();
                if let Do::OrderSounds { ids } = change {
                    let place = |id: &str| ids.iter().position(|other| other == id);
                    self.board.clips.sort_by_key(|clip| place(&clip.id));
                    self.board.save();
                } else {
                    self.board.sort_by_color();
                }
                (vec![Do::OrderSounds { ids }], None)
            }
            Do::BoardVolume { volume } => {
                let was = f64::from(self.board.volume);
                self.set_value(&crate::values::ValueId::BoardVolume, *volume as f32);
                (vec![Do::BoardVolume { volume: was }], None)
            }
            Do::SetHotkeys { keys } => {
                let all = |app: &Self| -> BTreeMap<String, Option<String>> {
                    let pads = app.board.clips.iter().map(|clip| hotkeys::pad(&clip.id));
                    let actions = ACTIONS.iter().map(|(name, ..)| (*name).to_owned());
                    actions
                        .chain(pads)
                        .map(|name| (name.clone(), app.hotkey(&name)))
                        .collect()
                };
                let before = all(self);
                for (action, keys) in keys {
                    let keys = keys
                        .as_deref()
                        .and_then(|keys| hotkeys::from_text(keys).ok());
                    self.set_hotkey(action, keys);
                }
                let after = all(self);
                // Also the one that lost its keys to this.
                let back = before
                    .into_iter()
                    .filter(|(name, keys)| after.get(name) != Some(keys))
                    .collect();
                (vec![Do::SetHotkeys { keys: back }], None)
            }
            Do::Look(look) => (vec![Do::Look(Box::new(self.put_look(look)))], None),
            Do::UseTheme { id, light } => (self.wear(id, *light), None),
            Do::MakeTheme {
                name,
                light,
                colors,
            } => {
                let Ok(theme) = made_theme(name, *light, colors) else {
                    return (Vec::new(), None);
                };
                let id = self.themes.add(theme);
                let mut back = self.wear(&id, *light);
                back.push(Do::RemoveTheme { id: id.clone() });
                (back, Some(id))
            }
            Do::RemoveTheme { id } => {
                if self.theme_editor.as_ref().is_some_and(|e| e.id == *id) {
                    self.theme_editor = None;
                }
                self.themes.remove(id);
                (Vec::new(), None)
            }
            Do::Plugin {
                key,
                favorite,
                hidden,
            } => {
                let hides = |app: &Self| app.library.shelf.hidden.contains(key);
                let was = (self.library.is_favorite(key), hides(self));
                if favorite.is_some_and(|on| on != was.0) {
                    self.library.toggle_favorite(key);
                }
                if let Some(on) = hidden.filter(|on| *on != hides(self)) {
                    self.library.hide(key, on);
                }
                // One ends the other, so both are put back: first the one that
                // was off, then the one that was on.
                let back = |favorite, hidden| Do::Plugin {
                    key: key.clone(),
                    favorite,
                    hidden,
                };
                let undo = if was.1 {
                    vec![back(Some(was.0), None), back(None, Some(was.1))]
                } else {
                    vec![back(None, Some(was.1)), back(Some(was.0), None)]
                };
                (undo, None)
            }
            Do::PlaySound { id } => {
                // The button stops one that plays; this only ever starts it.
                if !self.playing.iter().any(|sound| sound.id == *id) {
                    self.play_region(id);
                }
                (Vec::new(), None)
            }
            Do::Show { page } => {
                if let Some(tab) = MainTab::ALL.into_iter().find(|t| t.label() == page) {
                    self.show_tab(tab);
                } else if let Some(tab) = SettingsTab::ALL.into_iter().find(|t| t.label() == page) {
                    self.show_settings(tab);
                }
                (Vec::new(), None)
            }
            Do::Choose { what, of } => {
                match (what, of) {
                    (Choice::Sounds, _) => self.choose_sounds(cx),
                    (Choice::Themes, _) => self.choose_theme_files(cx),
                    (Choice::Presets, _) => self.import_preset(cx),
                    (Choice::Picture, Some(id)) => self.choose_picture(id.clone(), cx),
                    (Choice::ExportPreset, Some(name)) => self.export_preset(name, cx),
                    _ => {}
                }
                (Vec::new(), None)
            }
            Do::PresetsChanged { from, to } => {
                if from.is_some() && self.preset == *from {
                    self.use_preset_name(to.clone());
                }
                self.engine.request("presets", "presets.list", json!({}));
                (Vec::new(), None)
            }
        }
    }

    /// Uses a theme. Gives the way back to the one before, and to its mode.
    fn wear(&mut self, id: &str, light: bool) -> Vec<Do> {
        let mode = Look {
            mode: Some(self.theme_choice.clone()),
            ..Look::default()
        };
        let before = self.chosen_theme(light);
        self.use_theme(id, light);
        vec![Do::UseTheme { id: before, light }, Do::Look(Box::new(mode))]
    }

    /// Sets what `look` has, and gives what that was.
    fn put_look(&mut self, look: &Look) -> Look {
        let now = self.look();
        // As the user would find it written, whatever the case it came in.
        let pick = |given: &Option<String>, known: &[&'static str]| {
            let given = given.as_ref()?;
            known.iter().position(|k| k.eq_ignore_ascii_case(given))
        };
        let mut back = Look::default();
        if let Some(at) = pick(&look.mode, &MODES) {
            back.mode = now.mode;
            self.set_theme_choice(MODES[at]);
        }
        if let Some(at) = pick(
            &look.background,
            &BackdropKind::ALL.map(BackdropKind::label),
        ) {
            back.background = now.background;
            self.backdrop = BackdropKind::ALL[at];
            self.prefs.set("Background", json!(self.backdrop.label()));
        }
        if let Some(color) = look.tint.as_deref().and_then(parse_color) {
            back.tint = now.tint;
            self.tint.rgb = color >> 8;
            self.prefs
                .set("Tint", json!(format!("#{:06X}", self.tint.rgb)));
        }
        if let Some(percent) = look.tint_percent {
            back.tint_percent = now.tint_percent;
            let strength = percent as f32 / 100.0;
            self.set_value(&crate::values::ValueId::TintStrength, strength);
        }
        if let Some(percent) = look.scale_percent {
            back.scale_percent = now.scale_percent;
            self.set_scale(percent);
        }
        if let Some(at) = pick(&look.lists, &DENSITIES) {
            back.lists = now.lists;
            self.prefs.set("Lists", json!(DENSITIES[at]));
        }
        if let Some(at) = pick(&look.levels, &LevelStyle::ALL.map(LevelStyle::label)) {
            back.levels = now.levels;
            self.set_level_style(LevelStyle::ALL[at]);
        }
        if let Some(at) = pick(&look.mixer_layout, &mixer_layouts()) {
            back.mixer_layout = now.mixer_layout;
            self.set_mixer_view(MixerView::List(LAYOUTS[at].0));
        }
        if let Some(at) = pick(&look.mixer_size, &StripSize::ALL.map(StripSize::label)) {
            back.mixer_size = now.mixer_size;
            self.set_mixer_view(MixerView::Size(StripSize::ALL[at]));
        }
        if let Some(at) = pick(&look.mixer_place, &PLACES) {
            back.mixer_place = now.mixer_place;
            self.set_mixer_view(MixerView::Place(at as u8));
        }
        if let Some(at) = pick(&look.mixer_levels, &LEVELS.map(|(_, name)| name)) {
            back.mixer_levels = now.mixer_levels;
            self.set_mixer_view(MixerView::Levels(LEVELS[at].0));
        }
        if let Some(at) = pick(&look.soundboard_view, &VIEWS) {
            back.soundboard_view = now.soundboard_view;
            self.prefs.set("SoundboardView", json!(VIEWS[at]));
        }
        if let Some(pages) = &look.pages {
            back.pages = now.pages;
            for tab in PAGES {
                if let Some(on) = pages.get(tab.label()) {
                    self.turn_page_on(tab, *on);
                }
            }
        }
        if let Some(footer) = &look.footer {
            back.footer = now.footer;
            // First what comes, so that one is always there.
            for on in [true, false] {
                for module in Module::ALL {
                    let wanted = footer
                        .iter()
                        .find(|(name, _)| module.name().eq_ignore_ascii_case(name));
                    if wanted.is_some_and(|(_, w)| *w == on) && self.module_shown(module) != on {
                        self.toggle_module(module);
                    }
                }
            }
        }
        back
    }
}

/// Through the same reader as a theme's file: what isn't given is yap's own.
fn made_theme(
    name: &str,
    light: bool,
    colors: &BTreeMap<String, String>,
) -> Result<crate::themes::Theme, String> {
    let file = json!({ "yapTheme": 1, "name": name, "colors": colors,
        "appearance": if light { "light" } else { "dark" } });
    let mut found = from_file(&file.to_string(), name)?;
    if found.len() != 1 {
        return Err("that is not one theme".into());
    }
    Ok(found.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_known_is_taken() {
        let read = |value: Value| serde_json::from_value::<Do>(value);
        assert!(
            read(json!({ "do": "editSound", "id": "a", "startMs": 5.0 }))
                .is_ok_and(|d| matches!(d, Do::EditSound { start_ms: Some(ms), .. } if ms == 5.0))
        );
        assert!(read(json!({ "do": "look", "mode": "Dark" })).is_ok());
        for bad in [
            json!({ "do": "editSound", "id": "a", "file": "C:\\x.wav" }),
            json!({ "do": "look", "path": "x" }),
            json!({ "do": "choose", "what": "sounds", "path": "C:\\" }),
            json!({ "do": "run", "command": "x" }),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
        for change in [
            Do::SortSounds,
            Do::Look(Box::default()),
            Do::Plugin {
                key: "A|B".into(),
                favorite: Some(true),
                hidden: None,
            },
        ] {
            assert_eq!(read(json!(change)).unwrap(), change);
        }
    }

    #[test]
    fn a_made_theme_has_its_colours_and_can_be_read() {
        let colors = |list: &[(&str, &str)]| -> BTreeMap<String, String> {
            list.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        let good = colors(&[("window", "#101820"), ("text", "#F0F0F0")]);
        assert_eq!(check_colors(&good), Ok(()));
        for light in [false, true] {
            // yap's own colours pass their own check.
            let own = made_theme("Own", light, &BTreeMap::new()).unwrap();
            assert_eq!((own.light, check_readable(&own)), (light, Ok(())));
        }
        let theme = made_theme("Sea", false, &good).unwrap();
        assert_eq!(theme.name, "Sea");
        assert_eq!(theme.colors.get(Layer::Window), 0x1018_20FF);
        assert_eq!(check_readable(&theme), Ok(()));
        let same = colors(&[("window", "#101820"), ("text", "#182028")]);
        assert!(check_readable(&made_theme("x", false, &same).unwrap()).is_err());
        assert!(check_colors(&colors(&[("windows", "#101820")])).is_err());
        assert!(check_colors(&colors(&[("window", "red")])).is_err());
    }
}
