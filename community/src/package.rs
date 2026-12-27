//! What is shared: a chain of effects in yap's own preset format, with a name,
//! a few words and a licence.
//!
//! A package is checked field by field against a list of what may be in it,
//! and put together again from only that. A plugin is there by class ID and
//! name: never a file, and never its settings, which are the vendor's own
//! format and may hold anything.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use yap_eq_design::{CUT_SLOPES, EqShape, Response, Tone, sections};

pub const FORMAT: &str = "yap.community-preset";
/// The newest version this yap reads.
pub const VERSION: u64 = 1;
/// The largest package. A full chain of sixteen EQs is about 45 kB.
pub const MOST_BYTES: usize = 64 << 10;
pub const MOST_EFFECTS: usize = 16;
pub const MOST_BANDS: usize = 16;
pub const MOST_TAGS: usize = 4;
pub const MOST_TITLE: usize = 48;
pub const MOST_ABOUT: usize = 240;
/// How much louder a chain may make a voice without a limiter after it, in dB.
pub const MOST_BOOST: f32 = 12.0;

/// What a preset can be found under. A fixed list: nothing to moderate, and
/// no five spellings of the same thing.
pub const TAGS: [&str; 16] = [
    "singing",
    "rap",
    "streaming",
    "podcast",
    "gaming",
    "calls",
    "radio",
    "clean",
    "warm",
    "bright",
    "dark",
    "lo-fi",
    "robot",
    "character",
    "noisy room",
    "wide",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum License {
    /// Anyone may do anything with it.
    #[default]
    #[serde(rename = "CC0-1.0")]
    Zero,
    /// The same, as long as the creator is named.
    #[serde(rename = "CC-BY-4.0")]
    By,
}

impl License {
    pub const ALL: [Self; 2] = [Self::Zero, Self::By];

    pub fn label(self) -> &'static str {
        match self {
            Self::Zero => "CC0",
            Self::By => "CC BY 4.0",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::Zero => "Anyone can use and change it",
            Self::By => "The same, if they name you",
        }
    }
}

/// A third-party plugin a preset wants. Only what it is called: nothing here
/// says where to get it, and nothing is ever fetched or run because of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plugin {
    /// The VST3 class ID, 32 hex digits, which is how yap finds it.
    pub class_id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
}

impl Plugin {
    fn check(&self) -> Result<(), String> {
        if self.class_id.len() != 32 || !self.class_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("A plugin in it has no proper class ID.".into());
        }
        check_text("A plugin's name", &self.name, 1, 100)?;
        check_text("A plugin's vendor", &self.vendor, 0, 100)?;
        let plain = |c: char| c.is_ascii_alphanumeric() || ".-+ ".contains(c);
        if self.version.len() > 32 || !self.version.chars().all(plain) {
            return Err("A plugin's version is not one.".into());
        }
        Ok(())
    }

    /// The words to look it up with.
    pub fn search_words(&self) -> String {
        let quoted = self.name.replace('"', " ");
        format!("\"{}\" {} VST3 plugin", quoted.trim(), self.vendor.trim()).replace("  ", " ")
    }

    /// A web search for it. The address is always this search engine's; what
    /// the preset says is only ever the words.
    pub fn search_page(&self) -> String {
        let mut page = String::from(SEARCH);
        for byte in self.search_words().bytes() {
            if byte.is_ascii_alphanumeric() {
                page.push(byte.into());
            } else {
                page.push_str(&format!("%{byte:02X}"));
            }
        }
        page
    }
}

const SEARCH: &str = "https://duckduckgo.com/?q=";
/// Where [`Plugin::search_page`] leads.
pub const SEARCH_PLACE: &str = "duckduckgo.com";

#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub title: String,
    pub about: String,
    pub tags: Vec<String>,
    pub license: License,
    /// Who made it, as a file says. The service knows better and ignores it.
    pub creator: String,
    /// The effects in yap's preset format, except that a plugin is a [`Plugin`].
    pub effects: Vec<Value>,
}

/// Numbers an effect may have, and from where to where. They are the engine's
/// own limits; a test in the engine holds the two together.
const NUMBERS: [(&str, f32, f32); 14] = [
    ("gainDb", -60.0, 24.0),
    ("frequencyHz", 20.0, 20_000.0),
    ("q", 0.1, 20.0),
    ("thresholdDb", -100.0, 0.0),
    ("ratio", 1.0, 20.0),
    ("attackMs", 0.1, 200.0),
    ("releaseMs", 5.0, 2000.0),
    ("ceilingDb", -24.0, 0.0),
    ("kneeDb", 0.0, 24.0),
    ("mix", 0.0, 100.0),
    ("rangeDb", -100.0, 0.0),
    ("holdMs", 0.0, 2000.0),
    ("outputDb", -30.0, 30.0),
    ("semitones", -24.0, 24.0),
];
const SWITCHES: [&str; 5] = ["enabled", "inline", "highQuality", "voiceAware", "parallel"];
const KINDS: [&str; 14] = [
    "gain",
    "highPass",
    "equalizer",
    "gate",
    "compressor",
    "limiter",
    "plugin",
    "noiseSuppression",
    "pitch",
    "reverb",
    "delay",
    "doubler",
    "saturation",
    "tune",
];

/// A group of settings inside an effect.
struct Group {
    name: &'static str,
    numbers: &'static [(&'static str, f32, f32)],
    /// Whole numbers.
    counts: &'static [(&'static str, u64)],
    switches: &'static [&'static str],
    choices: &'static [(&'static str, &'static [&'static str])],
}

const BAND: Group = Group {
    name: "band",
    numbers: &[
        ("frequencyHz", 20.0, 20_000.0),
        ("gainDb", -30.0, 30.0),
        ("q", 0.1, 40.0),
        ("rangeDb", -30.0, 30.0),
        ("thresholdDb", -80.0, 0.0),
    ],
    counts: &[],
    switches: &["enabled"],
    choices: &[
        (
            "shape",
            &[
                "bell",
                "lowShelf",
                "highShelf",
                "lowCut",
                "highCut",
                "notch",
                "bandPass",
                "tiltShelf",
            ],
        ),
        ("placement", &["stereo", "left", "right", "mid", "side"]),
    ],
};

const GROUPS: [Group; 5] = [
    Group {
        name: "reverb",
        numbers: &[
            ("decayS", 0.2, 12.0),
            ("preDelayMs", 0.0, 200.0),
            ("size", 0.0, 100.0),
            ("highCutHz", 1000.0, 20_000.0),
            ("lowCutHz", 20.0, 1000.0),
            ("duckDb", 0.0, 24.0),
        ],
        counts: &[],
        switches: &[],
        choices: &[("style", &["plate", "hall", "room"])],
    },
    Group {
        name: "delay",
        numbers: &[
            ("timeMs", 10.0, 2000.0),
            ("bpm", 40.0, 240.0),
            ("feedback", 0.0, 95.0),
            ("lowCutHz", 20.0, 1000.0),
            ("highCutHz", 1000.0, 20_000.0),
            ("drive", 0.0, 100.0),
            ("duckDb", 0.0, 24.0),
        ],
        counts: &[],
        switches: &["pingPong", "throw", "throwing"],
        choices: &[(
            "note",
            &[
                "free",
                "half",
                "quarter",
                "dottedEighth",
                "eighth",
                "eighthTriplet",
                "sixteenth",
            ],
        )],
    },
    Group {
        name: "doubler",
        numbers: &[
            ("cents", 0.0, 25.0),
            ("spacingMs", 9.0, 40.0),
            ("width", 0.0, 100.0),
            ("lowCutHz", 20.0, 1000.0),
        ],
        counts: &[],
        switches: &[],
        choices: &[],
    },
    Group {
        name: "saturation",
        numbers: &[("driveDb", 0.0, 36.0), ("focusHz", 1000.0, 10_000.0)],
        counts: &[],
        switches: &[],
        choices: &[("style", &["tube", "console", "tape", "exciter"])],
    },
    Group {
        name: "tune",
        numbers: &[("speedMs", 0.0, 200.0)],
        counts: &[("tonic", 11), ("notes", 0x0fff), ("through", 0x0fff)],
        switches: &["twoVersions"],
        choices: &[(
            "scale",
            &[
                "major",
                "minor",
                "majorPentatonic",
                "minorPentatonic",
                "blues",
                "chromatic",
            ],
        )],
    },
];

fn unknown(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_graphic())
        .take(24)
        .collect();
    format!("It has a setting this yap doesn't know (“{name}”). A newer yap may open it.")
}

/// Writing that can't pretend to be something else: no control characters, no
/// invisible ones, none that turn the direction of the text around.
fn is_plain(c: char) -> bool {
    !c.is_control()
        && !matches!(c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFC}'
            | '\u{E0000}'..='\u{E0FFF}')
}

fn check_text(what: &str, text: &str, least: usize, most: usize) -> Result<(), String> {
    let length = text.chars().count();
    if length < least {
        return Err(format!("{what} is missing."));
    }
    if length > most {
        return Err(format!("{what} can have up to {most} characters."));
    }
    if text.trim() != text || !text.chars().all(is_plain) {
        return Err(format!("{what} has characters that can't be used."));
    }
    let lower = text.to_lowercase();
    if ["://", "www.", "discord.gg", ".com/"]
        .iter()
        .any(|link| lower.contains(link))
    {
        return Err(format!("{what} can't have a link in it."));
    }
    Ok(())
}

fn number(name: &str, value: &Value, least: f32, most: f32) -> Result<f32, String> {
    let given = value
        .as_f64()
        .ok_or_else(|| format!("{name} is not a number."))? as f32;
    if given.is_finite() && (least..=most).contains(&given) {
        Ok(given)
    } else {
        Err(format!("{name} has to be between {least} and {most}."))
    }
}

fn is_slope(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|v| CUT_SLOPES.contains(&(v as f32)))
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{what} can't be read."))
}

impl Group {
    fn check(&self, value: &Value) -> Result<(), String> {
        for (key, value) in object(value, self.name)? {
            let is = |name: &str| name == key;
            let name = || format!("{} {key}", self.name);
            if let Some((_, least, most)) = self.numbers.iter().find(|n| is(n.0)) {
                number(&name(), value, *least, *most)?;
            } else if let Some((_, most)) = self.counts.iter().find(|n| is(n.0)) {
                if value.as_u64().is_none_or(|v| v > *most) {
                    return Err(format!("{} has to be between 0 and {most}.", name()));
                }
            } else if self.switches.iter().any(|n| is(n)) {
                if !value.is_boolean() {
                    return Err(format!("{} has to be on or off.", name()));
                }
            } else if let Some((_, all)) = self.choices.iter().find(|n| is(n.0)) {
                if !value.as_str().is_some_and(|v| all.contains(&v)) {
                    return Err(unknown(value.as_str().unwrap_or(key)));
                }
            } else if self.name == "band" && is("slopeDb") {
                if !is_slope(value) {
                    return Err("A band's slope is not one yap has.".into());
                }
            } else {
                return Err(unknown(key));
            }
        }
        Ok(())
    }
}

fn check_effect(effect: &Value) -> Result<(), String> {
    let settings = object(effect, "An effect")?;
    let kind = settings
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !KINDS.contains(&kind) {
        return Err(unknown(kind));
    }
    for (key, value) in settings {
        let is = |name: &str| name == key;
        if let Some((_, least, most)) = NUMBERS.iter().find(|n| is(n.0)) {
            number(key, value, *least, *most)?;
        } else if SWITCHES.contains(&key.as_str()) {
            if !value.is_boolean() {
                return Err(format!("{key} has to be on or off."));
            }
        } else if let Some(group) = GROUPS.iter().find(|group| is(group.name)) {
            group.check(value)?;
        } else {
            match key.as_str() {
                "kind" => {}
                "slopeDb" if is_slope(value) => {}
                "slopeDb" => return Err("A cut's slope is not one yap has.".into()),
                "character" => {
                    let all = ["clean", "smooth", "punchy", "glue"];
                    if !value.as_str().is_some_and(|v| all.contains(&v)) {
                        return Err(unknown("character"));
                    }
                }
                "bands" => {
                    let bands = value.as_array().ok_or("An EQ's bands can't be read.")?;
                    if bands.len() > MOST_BANDS {
                        return Err(format!("An EQ can have up to {MOST_BANDS} bands."));
                    }
                    bands.iter().try_for_each(|band| BAND.check(band))?;
                }
                // `deny_unknown_fields`: one with a path or a state is refused.
                "plugin" if kind == "plugin" => {
                    Plugin::deserialize(value)
                        .map_err(|_| "A plugin in it has more than its name and ID.")?
                        .check()?;
                }
                _ => return Err(unknown(key)),
            }
        }
    }
    if kind == "plugin" && !settings.contains_key("plugin") {
        return Err("A plugin in it has no name.".into());
    }
    Ok(())
}

fn setting(effect: &Value, name: &str, usual: f32) -> f32 {
    effect[name].as_f64().map_or(usual, |v| v as f32)
}

fn is_on(value: &Value) -> bool {
    value["enabled"].as_bool().unwrap_or(true)
}

/// The most the chain can add to a voice, in dB, after its last limiter.
fn boost(effects: &[Value]) -> f32 {
    let mut boost = 0.0;
    for effect in effects.iter().filter(|effect| is_on(effect)) {
        let gain = setting(effect, "gainDb", 0.0);
        match effect["kind"].as_str().unwrap_or_default() {
            "limiter" => boost = 0.0,
            "gain" | "compressor" | "saturation" => boost += gain,
            "equalizer" => {
                let most = |band: &Value| {
                    setting(band, "gainDb", 0.0) + setting(band, "rangeDb", 0.0).max(0.0)
                };
                let highest = match effect["bands"].as_array() {
                    Some(bands) => bands
                        .iter()
                        .filter(|b| is_on(b))
                        .map(most)
                        .fold(0.0, f32::max),
                    None => gain.max(0.0),
                };
                boost += setting(effect, "outputDb", 0.0) + highest;
            }
            _ => {}
        }
    }
    boost
}

/// Brings an older package to the newest version, one step at a time. There is
/// only one version so far; the next adds its step here.
fn migrate(package: Value) -> Result<Value, String> {
    match package["version"].as_u64() {
        Some(VERSION) => Ok(package),
        Some(newer) if newer > VERSION => {
            Err("It was made with a newer yap. Update yap to open it.".into())
        }
        _ => Err("It isn't a version yap knows.".into()),
    }
}

impl Package {
    /// Reads a package from someone else and checks all of it.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MOST_BYTES {
            return Err("It is too large to be a preset.".into());
        }
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|_| "It isn't a community preset.")?;
        Self::from_value(value)
    }

    pub fn from_value(value: Value) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Outer {
            format: String,
            #[allow(dead_code)]
            version: u64,
            title: String,
            #[serde(default)]
            about: String,
            #[serde(default)]
            tags: Vec<String>,
            license: License,
            #[serde(default)]
            creator: String,
            chain: Chain,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Chain {
            effects: Vec<Value>,
        }
        if value["format"] != FORMAT {
            return Err("It isn't a community preset.".into());
        }
        let outer: Outer = serde_json::from_value(migrate(value)?)
            .map_err(|_| "It isn't put together like a community preset.")?;
        debug_assert_eq!(outer.format, FORMAT);
        let package = Self {
            title: outer.title,
            about: outer.about,
            tags: outer.tags,
            license: outer.license,
            creator: outer.creator,
            effects: outer.chain.effects,
        };
        package.check()?;
        Ok(package)
    }

    /// Everything a package has to be, wherever it comes from.
    pub fn check(&self) -> Result<(), String> {
        check_text("The name", &self.title, 1, MOST_TITLE)?;
        check_text("The description", &self.about, 0, MOST_ABOUT)?;
        check_text("The creator's name", &self.creator, 0, 32)?;
        if self.tags.len() > MOST_TAGS {
            return Err(format!("Up to {MOST_TAGS} tags fit."));
        }
        for (index, tag) in self.tags.iter().enumerate() {
            if !TAGS.contains(&tag.as_str()) || self.tags[..index].contains(tag) {
                return Err("One of its tags is not one yap has.".into());
            }
        }
        self.check_effects()?;
        if self.to_text().len() > MOST_BYTES {
            return Err("It is too large to be a preset.".into());
        }
        Ok(())
    }

    pub fn check_effects(&self) -> Result<(), String> {
        if self.effects.is_empty() {
            return Err("There are no effects in it.".into());
        }
        if self.effects.len() > MOST_EFFECTS {
            return Err(format!("A chain can have up to {MOST_EFFECTS} effects."));
        }
        self.effects.iter().try_for_each(check_effect)?;
        let boost = boost(&self.effects);
        if boost > MOST_BOOST {
            return Err(format!(
                "It can get {boost:.0} dB louder. It needs a limiter at the end."
            ));
        }
        Ok(())
    }

    pub fn to_value(&self) -> Value {
        let mut value = json!({
            "format": FORMAT,
            "version": VERSION,
            "title": self.title,
            "about": self.about,
            "tags": self.tags,
            "license": self.license,
            "chain": { "effects": self.effects },
        });
        if !self.creator.is_empty() {
            value["creator"] = json!(self.creator);
        }
        value
    }

    pub fn to_text(&self) -> String {
        format!("{:#}\n", self.to_value())
    }

    /// The plugins it wants, each once.
    pub fn plugins(&self) -> Vec<Plugin> {
        let mut plugins: Vec<Plugin> = Vec::new();
        for plugin in self.effects.iter().filter_map(plugin_of) {
            if !plugins.iter().any(|p| p.class_id == plugin.class_id) {
                plugins.push(plugin);
            }
        }
        plugins
    }

    pub fn kinds(&self) -> Vec<&str> {
        self.effects
            .iter()
            .filter_map(|e| e["kind"].as_str())
            .collect()
    }

    /// The same for two chains nobody could tell apart, whatever they are
    /// called: numbers count to about three digits, and only the effects that
    /// are on.
    pub fn fingerprint(&self) -> String {
        fn write(value: &Value, all: &mut String) {
            match value {
                Value::Number(number) => {
                    all.push_str(&format!("{:.2e} ", number.as_f64().unwrap_or(0.0)));
                }
                Value::Array(list) => list.iter().for_each(|value| write(value, all)),
                Value::Object(map) => {
                    let mut keys: Vec<_> = map.keys().collect();
                    keys.sort();
                    for key in keys {
                        all.push_str(key);
                        all.push(' ');
                        write(&map[key], all);
                    }
                }
                other => all.push_str(&format!("{other} ")),
            }
        }
        let mut all = String::new();
        for effect in self.effects.iter().filter(|effect| is_on(effect)) {
            match plugin_of(effect) {
                Some(plugin) => all.push_str(&plugin.class_id.to_lowercase()),
                None => write(effect, &mut all),
            }
            all.push('\n');
        }
        let digest = Sha256::digest(all.as_bytes());
        digest
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// What its filters do to the tone from 20 Hz to 20 kHz, in dB, for the
    /// picture on its card.
    pub fn tone(&self) -> Vec<i8> {
        const RATE: f64 = 48_000.0;
        let shape = |value: &Value| EqShape::deserialize(value).unwrap_or_default();
        let mut filters = Vec::new();
        for effect in self.effects.iter().filter(|effect| is_on(effect)) {
            let hz = setting(effect, "frequencyHz", 80.0);
            let q = setting(effect, "q", 0.707);
            match effect["kind"].as_str().unwrap_or_default() {
                "highPass" => {
                    let slope = setting(effect, "slopeDb", 12.0);
                    filters.push(sections(EqShape::LowCut, hz, 0.0, q, slope, RATE));
                }
                "equalizer" => match effect["bands"].as_array() {
                    Some(bands) => {
                        filters.extend(bands.iter().filter(|band| is_on(band)).map(|band| {
                            sections(
                                shape(&band["shape"]),
                                setting(band, "frequencyHz", 1000.0),
                                setting(band, "gainDb", 0.0),
                                setting(band, "q", 1.0),
                                setting(band, "slopeDb", 12.0),
                                RATE,
                            )
                        }));
                    }
                    None => {
                        let gain = setting(effect, "gainDb", 0.0);
                        filters.push(sections(EqShape::Bell, hz, gain, q, 12.0, RATE));
                    }
                },
                _ => {}
            }
        }
        (0..TONE_POINTS)
            .map(|index| {
                let share = index as f64 / (TONE_POINTS - 1) as f64;
                let tone = Tone::new(20.0 * 1000f64.powf(share), RATE);
                let all = filters.iter().fold(Response::FLAT, |all, filter| {
                    all.then(filter.response(tone))
                });
                all.db().round().clamp(-24.0, 24.0) as i8
            })
            .collect()
    }

    /// A name yap's own presets can have.
    pub fn preset_name(&self) -> String {
        let plain = |c: char| if r#"\/:*?"<>|"#.contains(c) { '-' } else { c };
        self.title
            .chars()
            .map(plain)
            .collect::<String>()
            .trim()
            .to_owned()
    }

    /// A preset for this PC: `find` says where the user has a plugin, and one
    /// they don't have is left out and named. Everything else stays as it is,
    /// so a missing plugin never takes the rest of the chain with it.
    pub fn to_preset(
        &self,
        name: &str,
        find: impl Fn(&Plugin) -> Option<String>,
    ) -> (Value, Vec<Plugin>) {
        let mut missing: Vec<Plugin> = Vec::new();
        let effects: Vec<Value> = self
            .effects
            .iter()
            .filter_map(|effect| {
                let Some(plugin) = plugin_of(effect) else {
                    return Some(effect.clone());
                };
                let Some(path) = find(&plugin) else {
                    if !missing.contains(&plugin) {
                        missing.push(plugin);
                    }
                    return None;
                };
                let mut effect = effect.clone();
                effect["plugin"] = json!({
                    "path": path,
                    "classId": plugin.class_id,
                    "name": plugin.name,
                    "vendor": plugin.vendor,
                });
                Some(effect)
            })
            .collect();
        let chain = json!({ "bypassed": false, "effects": effects });
        (
            json!({ "version": 1, "name": name, "chain": chain }),
            missing,
        )
    }
}

pub const TONE_POINTS: usize = 49;

fn plugin_of(effect: &Value) -> Option<Plugin> {
    Plugin::deserialize(effect.get("plugin")?).ok()
}

/// The effects of one of the user's chains as they are shared. Everything that
/// is only this PC's goes: where plugins are, their settings, their instances
/// and the names of effects. `version` says which version of a plugin it is.
pub fn shareable(effects: &[Value], version: impl Fn(&str) -> Option<String>) -> Vec<Value> {
    let text = |value: &Value| -> String {
        let text = value.as_str().unwrap_or_default();
        text.chars()
            .filter(|c| is_plain(*c))
            .take(100)
            .collect::<String>()
            .trim()
            .to_owned()
    };
    effects
        .iter()
        .map(|effect| {
            let mut kept: Map<String, Value> = effect
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, value)| !value.is_null() && *key != "label")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if let Some(plugin) = kept.get("plugin") {
                let class = text(&plugin["classId"]).to_uppercase();
                let known = version(&class).unwrap_or_default();
                let plugin = Plugin {
                    name: text(&plugin["name"]),
                    vendor: text(&plugin["vendor"]),
                    version: known.chars().take(32).collect(),
                    class_id: class,
                };
                kept.insert("plugin".into(), json!(plugin));
            }
            Value::Object(kept)
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const CLASS: &str = "0123456789ABCDEF0123456789ABCDEF";

    pub fn package(effects: Value) -> Value {
        json!({
            "format": FORMAT, "version": 1, "title": "Night radio", "about": "Close and low",
            "tags": ["radio", "warm"], "license": "CC0-1.0", "chain": { "effects": effects },
        })
    }

    fn with(effect: Value) -> Result<Package, String> {
        Package::from_value(package(json!([effect])))
    }

    #[test]
    fn a_package_survives_the_trip() {
        let value = package(json!([
            { "kind": "highPass", "frequencyHz": 80.0, "slopeDb": 24.0 },
            { "kind": "plugin", "mix": 60.0, "plugin": { "classId": CLASS, "name": "Air", "vendor": "Someone" } },
            { "kind": "tune", "tune": { "speedMs": 0.0, "scale": "minor", "tonic": 9, "notes": 2741 } },
            { "kind": "limiter", "gainDb": 6.0 },
        ]));
        let package = Package::from_value(value.clone()).unwrap();
        assert_eq!(package.to_value(), value);
        assert_eq!(Package::parse(&package.to_text()).unwrap(), package);
        assert_eq!(package.plugins()[0].name, "Air");
        assert_eq!(package.kinds(), ["highPass", "plugin", "tune", "limiter"]);
    }

    #[test]
    fn a_plugin_is_only_a_name() {
        let plugin = |more: Value| {
            let mut plugin = json!({ "classId": CLASS, "name": "Air" });
            plugin
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            with(json!({ "kind": "plugin", "plugin": plugin }))
        };
        assert!(plugin(json!({ "version": "1.2.0" })).is_ok());
        for more in [
            json!({ "path": r"\\server\share\evil.vst3" }),
            json!({ "path": "" }),
            json!({ "state": "AB+/" }),
            json!({ "controllerState": "AB+/" }),
            json!({ "id": "1" }),
            json!({ "url": "https://example.com/setup.exe" }),
            json!({ "classId": "nope" }),
            json!({ "classId": "../../../../../../../../evil.dll" }),
            json!({ "name": "" }),
            json!({ "name": "Air\u{202E}exe.3tsv" }),
            json!({ "name": "get it at https://example.com" }),
            json!({ "version": "1; calc" }),
        ] {
            assert!(plugin(more.clone()).is_err(), "{more}");
        }
        assert!(with(json!({ "kind": "plugin" })).is_err());
        let sneaked = json!({ "kind": "gain", "plugin": { "classId": CLASS, "name": "Air" } });
        assert!(with(sneaked).is_err());
    }

    #[test]
    fn anything_not_on_the_list_is_refused() {
        for effect in [
            json!({ "kind": "gain", "gainDb": 99.0 }),
            json!({ "kind": "gain", "gainDb": "6" }),
            json!({ "kind": "gain", "gainDb": null }),
            json!({ "kind": "gain", "command": "calc.exe" }),
            json!({ "kind": "gain", "label": "x" }),
            json!({ "kind": "convolver" }),
            json!({ "enabled": true }),
            json!("gain"),
            json!({ "kind": "highPass", "slopeDb": 13.0 }),
            json!({ "kind": "gate", "enabled": 1 }),
            json!({ "kind": "compressor", "character": "../x" }),
            json!({ "kind": "reverb", "reverb": { "decayS": 13.0 } }),
            json!({ "kind": "reverb", "reverb": { "style": "cave" } }),
            json!({ "kind": "reverb", "reverb": { "impulse": "C:\\x.wav" } }),
            json!({ "kind": "tune", "tune": { "notes": 4096 } }),
            json!({ "kind": "tune", "tune": { "tonic": -1 } }),
            json!({ "kind": "equalizer", "bands": vec![json!({}); 17] }),
            json!({ "kind": "equalizer", "bands": [{ "q": 0.0 }] }),
            json!({ "kind": "equalizer", "bands": {} }),
        ] {
            assert!(with(effect.clone()).is_err(), "{effect}");
        }
        assert!(Package::from_value(package(json!([]))).is_err());
        assert!(Package::from_value(package(json!(vec![json!({ "kind": "gain" }); 17]))).is_err());
        let change = |key: &str, value: Value| {
            let mut all = package(json!([{ "kind": "gain" }]));
            all[key] = value;
            Package::from_value(all)
        };
        assert!(change("about", json!("fine")).is_ok());
        for (key, value) in [
            ("version", json!(0)),
            ("version", json!(2)),
            ("version", json!("1")),
            ("format", json!("yap.preset")),
            ("title", json!("")),
            ("title", json!(" x")),
            ("title", json!("x".repeat(49))),
            ("title", json!("free \u{200B}stuff")),
            ("about", json!("see www.example.com")),
            ("about", json!("line\nbreak")),
            ("tags", json!(["singing", "singing"])),
            ("tags", json!(["whatever"])),
            ("license", json!("All rights reserved")),
            ("run", json!("calc.exe")),
        ] {
            assert!(change(key, value.clone()).is_err(), "{key} {value}");
        }
        assert!(
            change("version", json!(2))
                .unwrap_err()
                .contains("newer yap")
        );
    }

    #[test]
    fn broken_and_hostile_text_never_gets_through() {
        for text in ["", "null", "[]", "{", "{}", "1e999", "\u{feff}{}"] {
            assert!(Package::parse(text).is_err());
        }
        assert!(Package::parse(&"[".repeat(60_000)).is_err());
        assert!(Package::parse(&" ".repeat(MOST_BYTES + 1)).is_err());
        let good = package(json!([{ "kind": "gain", "gainDb": 3.0 }])).to_string();
        assert!(Package::parse(&good).is_ok());
        // Every byte wrong in turn must not bring yap down, or get odd
        // settings through.
        for at in 0..good.len() {
            for flip in [0x01u8, 0x10, 0x80] {
                let mut bad = good.clone().into_bytes();
                bad[at] ^= flip;
                if let Ok(package) = Package::parse(&String::from_utf8_lossy(&bad)) {
                    package.check().unwrap();
                }
            }
        }
    }

    #[test]
    fn a_loud_chain_needs_a_limiter() {
        let loud = json!({ "kind": "gain", "gainDb": 13.0 });
        let limiter = json!({ "kind": "limiter", "gainDb": 12.0 });
        let check = |effects: Value| Package::from_value(package(effects));
        assert!(check(json!([loud])).unwrap_err().contains("limiter"));
        assert!(check(json!([limiter, loud])).is_err());
        assert!(check(json!([loud, limiter])).is_ok());
        let mut off = limiter.clone();
        off["enabled"] = json!(false);
        assert!(check(json!([loud, off])).is_err());
        let half = json!({ "kind": "equalizer", "outputDb": 5.0, "bands": [{ "gainDb": 9.0 }] });
        assert!(check(json!([half])).is_err());
        let down = json!({ "kind": "gain", "gainDb": -6.0 });
        assert!(check(json!([down, loud])).is_ok());
    }

    #[test]
    fn sharing_leaves_this_pc_out() {
        let mine = json!([
            { "kind": "gain", "enabled": true, "label": "Sam's HD 600", "bands": null },
            { "kind": "plugin", "mix": 80.0, "plugin": {
                "id": "a1", "path": r"C:\Users\someone\VST3\Air.vst3", "classId": CLASS.to_lowercase(),
                "name": "Air\n", "vendor": "Someone", "state": "c2VjcmV0", "controllerState": "x" } },
        ]);
        let shared = shareable(mine.as_array().unwrap(), |class| {
            (class == CLASS).then(|| "2.1".to_owned())
        });
        let text = json!(shared).to_string();
        for private in [
            "Users",
            "someone\\",
            "c2VjcmV0",
            "HD 600",
            "\"id\"",
            "controllerState",
        ] {
            assert!(!text.contains(private), "{private}");
        }
        let package = Package::from_value(package(json!(shared))).unwrap();
        let plugin = &package.plugins()[0];
        assert_eq!(
            (plugin.name.as_str(), plugin.version.as_str()),
            ("Air", "2.1")
        );
        assert_eq!(package.effects[1]["mix"], 80.0);
    }

    #[test]
    fn a_missing_plugin_leaves_the_rest() {
        let plugin = json!({ "classId": CLASS, "name": "Air", "vendor": "Someone" });
        let package = Package::from_value(package(json!([
            { "kind": "gain", "gainDb": 2.0 },
            { "kind": "plugin", "plugin": plugin },
            { "kind": "plugin", "plugin": plugin },
            { "kind": "limiter" },
        ])))
        .unwrap();
        let (preset, missing) = package.to_preset("Mine", |_| None);
        assert_eq!(preset["chain"]["effects"].as_array().unwrap().len(), 2);
        assert_eq!(preset["name"], "Mine");
        assert_eq!(missing.len(), 1);
        let (preset, missing) = package.to_preset("Mine", |_| Some(r"C:\VST3\Air.vst3".into()));
        assert_eq!(preset["chain"]["effects"].as_array().unwrap().len(), 4);
        assert_eq!(
            preset["chain"]["effects"][1]["plugin"]["path"],
            r"C:\VST3\Air.vst3"
        );
        assert!(missing.is_empty());
    }

    #[test]
    fn a_search_is_only_ever_a_search() {
        let plugin = Plugin {
            class_id: CLASS.into(),
            name: "Air\" & calc.exe | #?q=//evil.example/x".into(),
            vendor: "Ünï %00".into(),
            version: String::new(),
        };
        let page = plugin.search_page();
        let words = page.strip_prefix("https://duckduckgo.com/?q=").unwrap();
        assert!(
            words
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'%')
        );
        let simple = Plugin {
            name: "Fresh Air".into(),
            vendor: "Slate".into(),
            ..plugin
        };
        assert_eq!(simple.search_words(), "\"Fresh Air\" Slate VST3 plugin");
    }

    #[test]
    fn the_same_sound_has_the_same_fingerprint() {
        let print = |effects: Value| Package::from_value(package(effects)).unwrap().fingerprint();
        let first = print(json!([{ "kind": "gain", "gainDb": 3.0 }]));
        assert_eq!(first, print(json!([{ "gainDb": 3.0001, "kind": "gain" }])));
        let off = json!({ "kind": "gate", "enabled": false });
        assert_eq!(
            first,
            print(json!([{ "kind": "gain", "gainDb": 3.0 }, off]))
        );
        assert_ne!(first, print(json!([{ "kind": "gain", "gainDb": 3.5 }])));
    }

    #[test]
    fn the_picture_follows_the_filters() {
        let tone = |effects: Value| Package::from_value(package(effects)).unwrap().tone();
        assert!(
            tone(json!([{ "kind": "gain", "gainDb": 6.0 }]))
                .iter()
                .all(|db| *db == 0)
        );
        let cut = tone(json!([{ "kind": "highPass", "frequencyHz": 200.0, "slopeDb": 24.0 }]));
        assert_eq!(cut.len(), TONE_POINTS);
        assert!(cut[0] == -24 && cut[TONE_POINTS - 1] == 0);
        let bell =
            json!({ "kind": "equalizer", "bands": [{ "gainDb": 6.0, "frequencyHz": 632.0 }] });
        assert_eq!(tone(json!([bell]))[TONE_POINTS / 2], 6);
    }
}
