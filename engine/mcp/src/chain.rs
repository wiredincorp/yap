//! Chains as an agent sees them: effects and settings by their names, never
//! plugin files or saved plugin state. And proposals, which are chains that
//! were checked but not yet put in place.

use std::collections::BTreeMap;

use micchain_core::chain::{ChainConfig, EffectConfig, EffectKind, MAX_EFFECTS, PluginRef};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use yap_voice::{catalog, render};

use crate::plugins::Installed;
use crate::{new_id, short_hash};

/// What a chain is right now, in a word. Any edit to it gives another.
pub fn revision(chain: &ChainConfig) -> String {
    let mut chain = chain.clone();
    for plugin in chain.effects.iter_mut().filter_map(|e| e.plugin.as_mut()) {
        // Comes and goes in what the engine sends.
        plugin.state = None;
        plugin.controller_state = None;
    }
    short_hash(json!(chain).to_string().as_bytes(), 12)
}

pub fn from_state(state: &Value) -> Result<ChainConfig, String> {
    parse(&state["settings"]["chain"])
}

pub fn parse(chain: &Value) -> Result<ChainConfig, String> {
    serde_json::from_value(chain.clone())
        .map_err(|e| format!("this yap has effects that yap-mcp doesn't know: {e}"))
}

pub(crate) fn view_effect(effect: &EffectConfig) -> Value {
    let mut out = json!({ "enabled": effect.enabled });
    if let Some(label) = &effect.label {
        out["label"] = json!(label);
    }
    match &effect.plugin {
        Some(plugin) if effect.kind == EffectKind::Plugin => {
            out["effect"] = json!("plugin");
            out["plugin"] = json!({
                "instanceId": plugin.id,
                "pluginId": plugin.class_id,
                "name": plugin.name,
                "vendor": plugin.vendor,
            });
            out["settings"] = json!({ "mix": effect.mix });
        }
        _ => {
            let mut settings = catalog::read(effect);
            out["effect"] = json!(catalog::effect_of(effect.kind).map(|e| e.id));
            if let Some(bands) = settings.remove("bands") {
                out["bands"] = bands;
            }
            out["settings"] = Value::Object(settings);
        }
    }
    out
}

pub fn view(chain: &ChainConfig) -> Value {
    let effects: Vec<Value> = chain
        .effects
        .iter()
        .enumerate()
        .map(|(index, effect)| {
            let mut out = view_effect(effect);
            out["index"] = json!(index);
            out
        })
        .collect();
    json!({ "revision": revision(chain), "bypassed": chain.bypassed, "effects": effects })
}

/// One effect of a proposed chain. Give exactly one of keep, effect or plugin.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct EffectInput {
    /// Take over the effect at this index of the current chain, with all its settings. The other fields change it.
    pub keep: Option<usize>,
    /// A new built-in effect, by its ID from list_effects.
    pub effect: Option<String>,
    /// A new plugin, by its pluginId from list_plugins.
    pub plugin: Option<String>,
    pub enabled: Option<bool>,
    /// Settings by their IDs from list_effects. What is left out stays as it is, or takes the default.
    pub settings: Option<Map<String, Value>>,
    /// All bands of an EQ. Replaces the ones it had.
    pub bands: Option<Vec<Map<String, Value>>>,
    /// Plugin parameters to set.
    pub parameters: Option<Vec<ParameterInput>>,
    /// Why, in a few words. The user can see it.
    pub why: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParameterInput {
    /// The parameter's id from get_plugin_parameters.
    pub id: u32,
    /// Its title from there, so that a mixed-up id is noticed.
    pub title: String,
    /// The new value, from 0 to 1 as VST3 has it.
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParameterSet {
    pub id: u32,
    pub title: String,
    pub value: f64,
}

#[derive(Debug, Clone)]
pub struct Proposal {
    pub id: String,
    pub note: String,
    pub base: ChainConfig,
    pub chain: ChainConfig,
    /// Where each effect was in the base, `None` for a new one.
    pub origin: Vec<Option<usize>>,
    /// Parameters to set, by plugin instance.
    pub parameters: BTreeMap<String, Vec<ParameterSet>>,
    pub why: Vec<Option<String>>,
    pub notes: Vec<String>,
}

impl Proposal {
    /// A whole new chain that takes nothing over.
    pub fn fresh(
        base: ChainConfig,
        chain: ChainConfig,
        why: Vec<Option<String>>,
        note: String,
        notes: Vec<String>,
    ) -> Self {
        Self {
            id: new_id("prop"),
            note,
            origin: vec![None; chain.effects.len()],
            chain: ChainConfig {
                bypassed: base.bypassed,
                ..chain
            },
            base,
            parameters: BTreeMap::new(),
            why,
            notes,
        }
    }

    /// Puts together what an agent asked for. `find` looks an installed
    /// plugin up by its ID.
    pub fn build(
        base: ChainConfig,
        inputs: &[EffectInput],
        note: String,
        find: impl Fn(&str) -> Result<Installed, String>,
    ) -> Result<Self, String> {
        let mut out = Self::fresh(
            base.clone(),
            ChainConfig::default(),
            Vec::new(),
            note,
            Vec::new(),
        );
        if inputs.is_empty() {
            return Err("a proposal needs at least one effect".into());
        }
        for (index, input) in inputs.iter().enumerate() {
            let at = |error: String| format!("effect {index}: {error}");
            let (effect, origin) = one(&base, input, &out.origin, &find).map_err(at)?;
            if let Some(parameters) = input.parameters.as_ref().filter(|p| !p.is_empty()) {
                let Some(plugin) = &effect.plugin else {
                    return Err(at("only a plugin has parameters; use settings".into()));
                };
                let mut set: Vec<ParameterSet> = Vec::new();
                for p in parameters {
                    if !p.value.is_finite() || !(0.0..=1.0).contains(&p.value) {
                        return Err(at(format!("parameter {:?} must be from 0 to 1", p.title)));
                    }
                    if set.iter().any(|s| s.id == p.id) {
                        return Err(at(format!("parameter {} is there twice", p.id)));
                    }
                    set.push(ParameterSet {
                        id: p.id,
                        title: p.title.clone(),
                        value: p.value,
                    });
                }
                out.parameters.insert(plugin.id.clone(), set);
            }
            out.chain.effects.push(effect);
            out.origin.push(origin);
            out.why.push(input.why.clone());
        }
        let last = out.chain.effects.iter().rfind(|e| e.enabled);
        if last.is_none_or(|e| e.kind != EffectKind::Limiter) {
            if out.chain.effects.len() == MAX_EFFECTS {
                return Err(format!(
                    "the chain has to end in a limiter, and {MAX_EFFECTS} effects are the most"
                ));
            }
            out.chain.effects.push(render::limiter());
            out.origin.push(None);
            out.why.push(Some("Holds peaks at -1 dBFS.".into()));
            out.notes
                .push("Added a limiter at the end, so nothing can get too loud.".into());
        }
        out.chain.validate()?;
        Ok(out)
    }

    pub fn base_revision(&self) -> String {
        revision(&self.base)
    }

    /// What would change, effect by effect, with the values before and after.
    pub fn diff(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for (index, effect) in self.base.effects.iter().enumerate() {
            if !self.origin.contains(&Some(index)) {
                out.push(json!({ "change": "removed", "was": index, "effect": name(effect) }));
            }
        }
        let mut last = None;
        for (index, (effect, origin)) in self.chain.effects.iter().zip(&self.origin).enumerate() {
            let mut entry = json!({ "index": index, "effect": name(effect) });
            if let Some(why) = &self.why[index] {
                entry["why"] = json!(why);
            }
            let parameters = effect
                .plugin
                .as_ref()
                .and_then(|p| self.parameters.get(&p.id));
            if let Some(parameters) = parameters {
                entry["parameters"] = parameters
                    .iter()
                    .map(|p| json!({ "id": p.id, "title": p.title, "to": p.value }))
                    .collect();
            }
            let Some(was) = origin else {
                entry["change"] = json!("added");
                entry["to"] = view_effect(effect);
                out.push(entry);
                continue;
            };
            let (before, after) = (view_effect(&self.base.effects[*was]), view_effect(effect));
            let mut settings = Map::new();
            for part in ["settings", "bands", "enabled"] {
                match (&before[part], &after[part]) {
                    (Value::Object(a), Value::Object(b)) => {
                        for (id, to) in b.iter().filter(|(id, to)| a.get(*id) != Some(to)) {
                            settings.insert(id.clone(), json!({ "from": a.get(id), "to": to }));
                        }
                    }
                    (a, b) if a != b => {
                        settings.insert(part.into(), json!({ "from": a, "to": b }));
                    }
                    _ => {}
                }
            }
            let moved = last.is_some_and(|last| *was < last);
            last = Some(last.map_or(*was, |last: usize| last.max(*was)));
            if settings.is_empty() && parameters.is_none() && !moved {
                continue;
            }
            entry["change"] = json!(if settings.is_empty() && parameters.is_none() {
                "moved"
            } else {
                "changed"
            });
            entry["was"] = json!(was);
            if !settings.is_empty() {
                entry["settings"] = Value::Object(settings);
            }
            out.push(entry);
        }
        out
    }

    /// The same in a few lines, for the question to the user.
    pub fn summary(&self) -> Vec<String> {
        let count = |change: &str| -> Vec<String> {
            self.diff()
                .iter()
                .filter(|d| d["change"] == change)
                .map(|d| crate::dialog::plain(d["effect"].as_str().unwrap_or("?"), 40))
                .collect()
        };
        let mut lines = Vec::new();
        for (change, word) in [
            ("added", "Adds"),
            ("changed", "Changes"),
            ("moved", "Moves"),
            ("removed", "Removes"),
        ] {
            let names = count(change);
            if !names.is_empty() {
                lines.push(format!("{word}: {}", names.join(", ")));
            }
        }
        if lines.is_empty() {
            lines.push("Changes nothing".into());
        }
        lines
    }

    pub fn view(&self) -> Value {
        json!({
            "proposalId": self.id,
            "note": self.note,
            "baseRevision": self.base_revision(),
            "chain": view(&self.chain),
            "summary": self.summary(),
            "notes": self.notes,
        })
    }
}

fn name(effect: &EffectConfig) -> String {
    match (&effect.plugin, catalog::effect_of(effect.kind)) {
        (Some(plugin), _) if effect.kind == EffectKind::Plugin => plugin.name.clone(),
        (_, Some(effect)) => effect.name.to_owned(),
        _ => "Effect".to_owned(),
    }
}

fn one(
    base: &ChainConfig,
    input: &EffectInput,
    taken: &[Option<usize>],
    find: &impl Fn(&str) -> Result<Installed, String>,
) -> Result<(EffectConfig, Option<usize>), String> {
    let none = Map::new();
    let settings = input.settings.as_ref().unwrap_or(&none);
    let (mut effect, origin) = match (&input.keep, &input.effect, &input.plugin) {
        (Some(index), None, None) => {
            let effect = base.effects.get(*index).ok_or_else(|| {
                format!(
                    "there is nothing to keep at {index}; the chain has {} effects",
                    base.effects.len()
                )
            })?;
            if taken.contains(&Some(*index)) {
                return Err(format!("the effect at {index} is kept twice"));
            }
            (effect.clone(), Some(*index))
        }
        (None, Some(id), None) => (catalog::build(id, &none, None)?, None),
        (None, None, Some(id)) => {
            let plugin = find(id)?;
            let effect = EffectConfig {
                kind: EffectKind::Plugin,
                plugin: Some(PluginRef {
                    id: new_id("mcp"),
                    path: plugin.path,
                    class_id: plugin.class_id,
                    name: plugin.name,
                    vendor: plugin.vendor,
                    ..Default::default()
                }),
                ..Default::default()
            };
            (effect, None)
        }
        _ => return Err("give exactly one of keep, effect and plugin".into()),
    };
    if effect.kind == EffectKind::Plugin {
        if input.bands.is_some() {
            return Err("a plugin has parameters, not bands".into());
        }
        for (id, value) in settings {
            match value.as_f64().filter(|x| (0.0..=100.0).contains(x)) {
                Some(mix) if id == "mix" => effect.mix = mix as f32,
                _ if id == "mix" => return Err("mix must be between 0 and 100 %".into()),
                _ => {
                    return Err(format!(
                        "a plugin has no setting {id:?}, only mix; the rest are its parameters"
                    ));
                }
            }
        }
    } else if !settings.is_empty() || input.bands.is_some() {
        let label = effect.label.take();
        effect = catalog::change(&effect, settings, input.bands.as_deref())?;
        effect.label = label;
    }
    if let Some(enabled) = input.enabled {
        effect.enabled = enabled;
    }
    Ok((effect, origin))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(value: Value) -> Vec<EffectInput> {
        serde_json::from_value(value).unwrap()
    }

    fn no_plugins(_: &str) -> Result<Installed, String> {
        Err("no such plugin".into())
    }

    fn base() -> ChainConfig {
        parse(&json!({ "bypassed": false, "effects": [
            { "kind": "highPass", "frequencyHz": 90.0 },
            { "kind": "plugin", "plugin": { "id": "one", "path": "C:/secret/x.vst3",
                "classId": "0123456789abcdef0123456789abcdef", "name": "Thing", "vendor": "V" } },
            { "kind": "limiter" },
        ] }))
        .unwrap()
    }

    #[test]
    fn a_view_has_no_paths_and_no_state() {
        let mut chain = base();
        chain.effects[1].plugin.as_mut().unwrap().state = Some("c2VjcmV0".into());
        let text = view(&chain).to_string();
        assert!(
            !text.contains("secret") && !text.contains("c2VjcmV0"),
            "{text}"
        );
        assert!(text.contains("\"instanceId\":\"one\""));
        assert_eq!(revision(&chain), revision(&base()), "state is not an edit");
        chain.effects[0].frequency_hz = 91.0;
        assert_ne!(revision(&chain), revision(&base()));
    }

    #[test]
    fn effects_can_be_kept_changed_moved_and_left_out() {
        let p = Proposal::build(
            base(),
            &input(json!([
                { "keep": 1 },
                { "keep": 0, "settings": { "frequencyHz": 100 }, "why": "less rumble" },
                { "effect": "compressor", "settings": { "ratio": 4 } },
                { "keep": 2 },
            ])),
            "x".into(),
            no_plugins,
        )
        .unwrap();
        assert_eq!(p.chain.effects.len(), 4);
        assert_eq!(p.chain.effects[0].plugin, base().effects[1].plugin);
        let diff = p.diff();
        assert_eq!(diff.len(), 2, "{diff:?}");
        assert_eq!(
            diff[0]["settings"]["frequencyHz"],
            json!({ "from": 90, "to": 100 })
        );
        assert_eq!(diff[1]["change"], "added");
        assert_eq!(p.summary(), ["Adds: Compressor", "Changes: High-pass"]);
        let p = Proposal::build(
            base(),
            &input(json!([{ "keep": 2 }])),
            String::new(),
            no_plugins,
        )
        .unwrap();
        assert_eq!(p.summary(), ["Removes: High-pass, Thing"]);
    }

    #[test]
    fn a_limiter_always_ends_it() {
        for effects in [
            json!([{ "effect": "gain" }]),
            json!([{ "keep": 2 }, { "effect": "gain" }]),
            json!([{ "keep": 0 }, { "keep": 2, "enabled": false }]),
        ] {
            let p = Proposal::build(base(), &input(effects), String::new(), no_plugins).unwrap();
            let last = p.chain.effects.last().unwrap();
            assert!(last.enabled && last.kind == EffectKind::Limiter);
            assert_eq!(p.notes.len(), 1);
        }
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        let error =
            |value| Proposal::build(base(), &input(value), String::new(), no_plugins).unwrap_err();
        assert!(error(json!([])).contains("at least one"));
        assert!(error(json!([{}])).contains("exactly one"));
        assert!(error(json!([{ "keep": 0, "effect": "gain" }])).contains("exactly one"));
        assert!(error(json!([{ "keep": 7 }])).contains("nothing to keep"));
        assert!(error(json!([{ "keep": 0 }, { "keep": 0 }])).contains("twice"));
        assert!(
            error(json!([{ "effect": "gain", "settings": { "gainDb": 90 } }]))
                .contains("between -60 and 24")
        );
        assert!(error(json!([{ "plugin": "abc" }])).contains("no such plugin"));
        assert!(error(json!([{ "effect": "gain", "parameters": [{ "id": 1, "title": "a", "value": 0.5 }] }])).contains("only a plugin"));
        assert!(
            error(json!([{ "keep": 1, "parameters": [{ "id": 1, "title": "a", "value": 1.5 }] }]))
                .contains("0 to 1")
        );
        assert!(error(json!([{ "keep": 1, "settings": { "path": "C:/" } }])).contains("only mix"));
        assert!(
            serde_json::from_value::<EffectInput>(json!({ "effect": "gain", "path": "C:/" }))
                .is_err()
        );
        assert!(
            serde_json::from_value::<EffectInput>(json!({ "keep": 1, "state": "AAAA" })).is_err()
        );
    }
}
