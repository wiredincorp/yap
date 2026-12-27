//! Tools for the rest of what the engine does: effects on mixer channels and
//! headphones, groups and mixes, audio options, levels and plugin health.

use std::collections::BTreeMap;

use micchain_core::chain::{ChainConfig, EffectKind};
use micchain_core::devices::DataFlow;
use micchain_engine::settings::{AudioSettings, EnginePreset};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use yap_voice::measure::loudness;
use yap_voice::render;

use super::{Context, LOUDEST_LUFS, Nothing, Reply, YapServer, aside, reply};
use crate::chain::{EffectInput, Proposal, parse, revision, view};
use crate::dialog::plain;
use crate::levels;
use crate::reverse::{Place, Step};
use crate::store::DEMO;

/// How much louder effects may make a voice where there is no preview.
const MOST_LOUDER_LU: f64 = 6.0;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MeasureLevels {
    /// From 1 to 15. Usually 4.
    seconds: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChannelEffects {
    /// From get_mixer.
    channel_id: String,
    /// All its effects in order, as in propose_chain, but built-in ones only. An empty list takes all out.
    effects: Vec<EffectInput>,
    /// The revision of its chain in get_mixer, which the keep indexes are about.
    base_revision: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HeadphoneEffects {
    /// All effects on what the user hears, in order, as in propose_chain, but built-in ones only. An empty list takes all out.
    effects: Vec<EffectInput>,
    /// The revision of the headphones' chain in get_audio_settings.
    base_revision: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SetHeadphones {
    /// Whether effects on what the user hears are on.
    enabled: Option<bool>,
    /// The output apps play to, by its ID from list_devices. Must not be the headphones themselves.
    source: Option<String>,
    /// The headphones, by their ID from list_devices.
    output: Option<String>,
    /// Volume after the effects, from -60 to 6 dB.
    gain_db: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewName {
    /// 1 to 40 characters.
    name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupId {
    /// From get_mixer, such as "group-1".
    channel_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppGroup {
    /// From list_apps.
    exe: String,
    /// The mixer channel for apps it goes to, from get_mixer. "apps" is the usual one.
    channel_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MixId {
    /// From get_mixer.
    mix_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetMix {
    /// From get_mixer.
    mix_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    muted: Option<bool>,
    /// The microphone's level in it, from 0 to 1.
    #[serde(default)]
    mic: Option<f64>,
    /// Levels from 0 to 1 by channelId. Channels left out keep theirs.
    #[serde(default)]
    levels: Option<BTreeMap<String, f64>>,
    /// Where it plays: up to 4 output devices from list_devices, in place of the ones it has.
    #[serde(default)]
    outputs: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Preset {
    /// yap chooses the options below itself
    Auto,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AsioBuffer {
    Lowest,
    Balanced,
    Safe,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Channels {
    Mono,
    Mix,
    Stereo,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HearYourself {
    FullChain,
    SkipSlow,
    MicOnly,
}

/// What is left out stays.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AudioOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    engine_preset: Option<Preset>,
    /// Windows' small buffers.
    #[serde(skip_serializing_if = "Option::is_none")]
    low_latency: Option<bool>,
    /// The microphone for yap alone: no other app can use it.
    #[serde(skip_serializing_if = "Option::is_none")]
    exclusive_capture: Option<bool>,
    /// The output for yap alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    exclusive_render: Option<bool>,
    /// The interface's own ASIO driver.
    #[serde(skip_serializing_if = "Option::is_none")]
    asio: Option<bool>,
    /// From list_asio_drivers.
    #[serde(skip_serializing_if = "Option::is_none")]
    asio_driver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    asio_buffer: Option<AsioBuffer>,
    /// Extra delay against dropouts, from 0 to 50 ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    margin_ms: Option<f64>,
    /// Which of the interface's inputs the microphone is.
    #[serde(skip_serializing_if = "Option::is_none")]
    input_channels: Option<Channels>,
    /// The input for mono, counted from 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_channel: Option<u16>,
    /// What the user hears of their own voice.
    #[serde(skip_serializing_if = "Option::is_none")]
    monitor_tap: Option<HearYourself>,
    /// Puts the interface's own gain back when something else moves it.
    #[serde(skip_serializing_if = "Option::is_none")]
    gain_lock: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ResumePlugin {
    /// One plugin, by its instanceId from get_chain. Without it, all that were stopped.
    instance_id: Option<String>,
}

fn map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err("a name has 1 to 40 characters".into());
    }
    Ok(name.to_owned())
}

fn percent(value: &Value) -> String {
    format!("{:.0} %", value.as_f64().unwrap_or(0.0) * 100.0)
}

fn fraction(what: &str, value: f64) -> Result<(), String> {
    if (0.0..=1.0).contains(&value) {
        Ok(())
    } else {
        Err(format!("{what} must be from 0 to 1"))
    }
}

/// A change to the engine's settings, before anyone was asked about it.
pub(super) struct Wanted<'a> {
    pub tool: &'a str,
    pub what: String,
    pub details: Vec<String>,
    pub place: Place,
    pub patch: Map<String, Value>,
    /// What must still be so once the user agreed: the chain's revision.
    pub base: Option<&'a str>,
}

impl YapServer {
    pub(super) async fn change_settings(&self, context: &Context, w: Wanted<'_>) -> Reply {
        let granted = self.permit(context, w.tool, &w.what, w.details).await?;
        let _one = self.changing.lock().await;
        let result = async {
            if let Some(base) = w.base {
                let now = w.place.look(&self.engine).await?;
                if revision(&parse(&now["chain"])?) != base {
                    return Err("it was changed meanwhile. Look at it again".into());
                }
            }
            Step::settings(&self.engine, w.place, &w.patch, &w.what).await
        }
        .await;
        self.log(
            context,
            w.tool,
            &w.what,
            json!({ "granted": granted, "error": result.as_ref().err() }),
        );
        let step = result?;
        let Step::Settings { was, now, .. } = &step else {
            return Err("yap-mcp lost track of its own change".into());
        };
        let shown = |settings: &Map<String, Value>| {
            let mut out = settings.clone();
            if let Some(chain) = out.get_mut("chain") {
                *chain = parse(chain).map(|c| view(&c)).unwrap_or_default();
            }
            out
        };
        let out = json!({ "was": shown(was), "now": shown(now), "canBeUndone": true });
        self.with(|work| work.undos.push(step));
        reply(out)
    }

    /// Built-in effects for a place without a preview. A limiter ends them,
    /// and what they do to a made-up voice must not be much louder.
    async fn effects_without_preview(
        &self,
        base: ChainConfig,
        base_revision: &str,
        effects: &[EffectInput],
    ) -> Result<(ChainConfig, Vec<String>), String> {
        if revision(&base) != base_revision {
            return Err("its effects are not the ones you looked at. Look at them again".into());
        }
        if effects.is_empty() {
            let chain = ChainConfig {
                bypassed: base.bypassed,
                ..ChainConfig::default()
            };
            return Ok((chain, vec!["Takes all effects out".into()]));
        }
        let proposal = Proposal::build(base.clone(), effects, String::new(), |_| {
            Err("only yap's built-in effects can be used here".into())
        })?;
        if proposal
            .chain
            .effects
            .iter()
            .any(|e| e.kind == EffectKind::Plugin)
        {
            return Err("only yap's built-in effects can be used here".into());
        }
        let voice = self.clip(DEMO).await?;
        let (before, after) = (base, proposal.chain.clone());
        let loud = aside(move || {
            let of = |chain: ChainConfig| {
                let chain = ChainConfig {
                    bypassed: false,
                    ..chain
                };
                render::render(&voice, &chain).map(|r| loudness(&r.clip).unwrap_or(-70.0))
            };
            Ok::<_, String>((of(before)?, of(after)?))
        })
        .await??;
        if loud.1 > LOUDEST_LUFS || loud.1 > loud.0 + MOST_LOUDER_LU {
            return Err(format!(
                "a voice would be {:.1} dB louder through it, and there is no preview here. Lower a gain",
                loud.1 - loud.0
            ));
        }
        let mut details = proposal.summary();
        details.extend(proposal.notes.iter().cloned());
        if details.is_empty() {
            return Err("that is what there is already".into());
        }
        Ok((proposal.chain, details))
    }

    /// The name of a device of this kind, by its ID.
    async fn output_name(&self, id: &str) -> Result<String, String> {
        let list = self.engine.call("devices.list", Value::Null).await?;
        let flow = json!(DataFlow::Render);
        list["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|d| d["id"] == json!(id) && d["flow"] == flow)
            .and_then(|d| d["name"].as_str())
            .map(|name| plain(name, 80))
            .ok_or_else(|| format!("there is no output {id:?}; see list_devices"))
    }

    async fn mixer_part(&self, place: &Place) -> Result<(Value, String), String> {
        let part = place.look(&self.engine).await?;
        let name = plain(part["name"].as_str().unwrap_or("?"), 40);
        Ok((part, name))
    }
}

#[tool_router(router = engine_tools, vis = "pub(super)")]
impl YapServer {
    #[tool(
        description = "Reads yap's level meters for a few seconds while the user talks: peaks before and after the effects, and the delay. Only numbers; nothing is recorded, and stopped audio is not started."
    )]
    async fn measure_levels(&self, Parameters(p): Parameters<MeasureLevels>) -> Reply {
        let seconds = p.seconds.unwrap_or(4.0);
        if !(1.0..=15.0).contains(&seconds) {
            return Err("seconds must be from 1 to 15".into());
        }
        reply(levels::measure(&self.engine, seconds).await?)
    }

    #[tool(description = "How far behind the sound is, and what each part of yap adds to that.")]
    async fn get_delay(&self, _: Parameters<Nothing>) -> Reply {
        reply(json!({ "delay": self.engine.call("audio.delay", Value::Null).await? }))
    }

    #[tool(
        description = "Virtual cables installed on this PC, and what keeps other programs from hearing yap through them. Changes nothing."
    )]
    async fn list_cables(&self, _: Parameters<Nothing>) -> Reply {
        reply(self.engine.call("cables.list", Value::Null).await?)
    }

    #[tool(description = "ASIO drivers installed on this PC, by name. Opens none of them.")]
    async fn list_asio_drivers(&self, _: Parameters<Nothing>) -> Reply {
        reply(self.engine.call("asio.drivers", Value::Null).await?)
    }

    #[tool(
        description = "What yap learned about each plugin it loaded: how long that took, its delay, and whether it crashed or was stopped."
    )]
    async fn get_plugin_health(&self, _: Parameters<Nothing>) -> Reply {
        let mut known = self
            .engine
            .call("plugins.compatibility", Value::Null)
            .await?;
        for plugin in known["plugins"].as_array_mut().into_iter().flatten() {
            if let Some(plugin) = plugin.as_object_mut() {
                // Has the user's folders in it.
                plugin.remove("path");
                plugin.remove("module");
            }
        }
        let live = self.engine.state().await?["plugins"].take();
        reply(json!({ "plugins": known["plugins"], "inTheChainNow": live }))
    }

    #[tool(
        description = "Loads a plugin again that yap stopped after a crash, once the user agrees. It may crash again."
    )]
    async fn resume_plugins(
        &self,
        Parameters(p): Parameters<ResumePlugin>,
        context: Context,
    ) -> Reply {
        let chain = self.chain().await?;
        let (what, params) = match &p.instance_id {
            Some(id) => {
                let plugin = chain
                    .effects
                    .iter()
                    .filter_map(|e| e.plugin.as_ref())
                    .find(|plugin| plugin.id == *id)
                    .ok_or("there is no such plugin in the chain; see get_chain")?;
                let what = format!("start {} again", plain(&plugin.name, 60));
                (what, json!({ "id": id }))
            }
            None => ("start the plugins again that yap stopped".into(), json!({})),
        };
        let details = vec!["yap stopped it because it crashed. That can happen again.".into()];
        let state = self
            .change(
                &context,
                "resume_plugins",
                &what,
                details,
                "plugins.resume",
                params,
            )
            .await?;
        reply(json!({ "plugins": state["plugins"] }))
    }

    #[tool(
        description = "Replaces the effects of a mixer channel with built-in ones, once the user agrees. A limiter ends them. Refused if it would make a voice much louder. Can be undone."
    )]
    async fn set_channel_effects(
        &self,
        Parameters(p): Parameters<ChannelEffects>,
        context: Context,
    ) -> Reply {
        let place = Place::Channel(p.channel_id);
        let (channel, name) = self.mixer_part(&place).await?;
        let base = parse(&channel["chain"])?;
        let (chain, details) = self
            .effects_without_preview(base, &p.base_revision, &p.effects)
            .await?;
        self.change_settings(
            &context,
            Wanted {
                tool: "set_channel_effects",
                what: format!("change the effects of \"{name}\" in the mixer"),
                details,
                place,
                patch: map(json!({ "chain": chain })),
                base: Some(&p.base_revision),
            },
        )
        .await
    }

    #[tool(
        description = "Replaces the effects on everything the user hears with built-in ones, once they agree. A limiter ends them. Refused if it would get much louder. Can be undone."
    )]
    async fn set_headphone_effects(
        &self,
        Parameters(p): Parameters<HeadphoneEffects>,
        context: Context,
    ) -> Reply {
        let now = Place::Headphones.look(&self.engine).await?;
        let base = parse(&now["chain"])?;
        let (chain, mut details) = self
            .effects_without_preview(base, &p.base_revision, &p.effects)
            .await?;
        if now["enabled"] == json!(true) {
            details.push("You hear it at once in everything that plays.".into());
        }
        self.change_settings(
            &context,
            Wanted {
                tool: "set_headphone_effects",
                what: "change the effects on what you hear".into(),
                details,
                place: Place::Headphones,
                patch: map(json!({ "chain": chain })),
                base: Some(&p.base_revision),
            },
        )
        .await
    }

    #[tool(
        description = "Turns the effects on what the user hears on or off, or chooses their devices and volume, once they agree. Can be undone."
    )]
    async fn set_headphones(
        &self,
        Parameters(p): Parameters<SetHeadphones>,
        context: Context,
    ) -> Reply {
        let mut patch = Map::new();
        let mut details = Vec::new();
        let now = Place::Headphones.look(&self.engine).await?;
        if let Some(on) = p.enabled {
            patch.insert("enabled".into(), json!(on));
            let word = if on { "On" } else { "Off" };
            details.push(format!("Headphone effects: {word}"));
        }
        for (id, key, what) in [
            (&p.source, "sourceDeviceId", "Takes what plays on"),
            (&p.output, "outputDeviceId", "Plays it on"),
        ] {
            if let Some(id) = id {
                details.push(format!("{what}: {}", self.output_name(id).await?));
                patch.insert(key.into(), json!(id));
            }
        }
        let device = |key: &str| patch.get(key).unwrap_or(&now[key]).clone();
        let (source, output) = (device("sourceDeviceId"), device("outputDeviceId"));
        if !source.is_null() && source == output {
            return Err("it can't take in the same output it plays on: that would loop".into());
        }
        if let Some(gain) = p.gain_db {
            if !(-60.0..=6.0).contains(&gain) {
                return Err("gainDb must be from -60 to 6".into());
            }
            patch.insert("gainDb".into(), json!(gain));
            details.push(format!(
                "Volume from {:.1} dB to {gain:.1} dB",
                now["gainDb"].as_f64().unwrap_or(0.0)
            ));
        }
        if details.is_empty() {
            return Err("say what to change".into());
        }
        details.push("It changes everything you hear on this PC.".into());
        self.change_settings(
            &context,
            Wanted {
                tool: "set_headphones",
                what: "change your headphone effects' setup".into(),
                details,
                place: Place::Headphones,
                patch,
                base: None,
            },
        )
        .await
    }

    #[tool(
        description = "Adds a mixer channel for apps, once the user agrees. No app is in it yet; set_app_group puts one there."
    )]
    async fn add_app_group(&self, Parameters(p): Parameters<NewName>, context: Context) -> Reply {
        let name = name(&p.name)?;
        let what = format!("add the mixer channel \"{}\"", plain(&name, 40));
        let made = self
            .change(
                &context,
                "add_app_group",
                &what,
                vec![],
                "channels.addGroup",
                json!({ "name": name }),
            )
            .await?;
        reply(json!({ "channelId": made["id"], "name": name }))
    }

    #[tool(
        description = "Puts an app in another mixer channel for apps, once the user agrees. Whether others hear the app stays as it is."
    )]
    async fn set_app_group(&self, Parameters(p): Parameters<AppGroup>, context: Context) -> Reply {
        let app = self.app(&p.exe).await?;
        let place = Place::Channel(p.channel_id.clone());
        let (channel, group) = self.mixer_part(&place).await?;
        if channel["kind"] != "apps" {
            return Err("only channels for apps can have apps".into());
        }
        // A channel others hear louder would share more of the app.
        let audible = |c: &Value| c["muted"] != json!(true) && c["level"].as_f64() > Some(0.0);
        if app["enabled"] == json!(true) && audible(&channel) {
            let was = app["group"].as_str().filter(|g| !g.is_empty());
            let was = Place::Channel(was.unwrap_or("apps").to_owned());
            if !audible(&was.look(&self.engine).await?) {
                return Err("others can't hear this app where it is now, but would there. That is left to the user".into());
            }
        }
        let what = format!(
            "move {} to the mixer channel \"{group}\"",
            plain(app["name"].as_str().unwrap_or("an app"), 40)
        );
        self.change(
            &context,
            "set_app_group",
            &what,
            vec![],
            "apps.set",
            json!({ "exe": app["exe"], "group": p.channel_id }),
        )
        .await?;
        reply(json!({ "exe": app["exe"], "was": app["group"], "channelId": p.channel_id }))
    }

    #[tool(
        description = "Removes a mixer channel for apps for good, with its effects, once the user agrees. Its apps go back to the usual one."
    )]
    async fn remove_app_group(
        &self,
        Parameters(p): Parameters<GroupId>,
        context: Context,
    ) -> Reply {
        let (channel, name) = self
            .mixer_part(&Place::Channel(p.channel_id.clone()))
            .await?;
        if channel["kind"] != "apps" || p.channel_id == "apps" {
            return Err("only channels the user added can be removed".into());
        }
        let details = vec!["Its effects and levels can't be brought back.".into()];
        self.change(
            &context,
            "remove_app_group",
            &format!("remove the mixer channel \"{name}\""),
            details,
            "channels.removeGroup",
            json!({ "id": p.channel_id }),
        )
        .await?;
        reply(json!({ "removed": p.channel_id }))
    }

    #[tool(
        description = "Adds a mix of the user's own, once they agree. It plays nowhere until set_mix gives it an output."
    )]
    async fn add_mix(&self, Parameters(p): Parameters<NewName>, context: Context) -> Reply {
        let name = name(&p.name)?;
        let what = format!("add the mix \"{}\"", plain(&name, 40));
        let made = self
            .change(
                &context,
                "add_mix",
                &what,
                vec![],
                "mixes.add",
                json!({ "name": name }),
            )
            .await?;
        reply(json!({ "mixId": made["id"], "name": name }))
    }

    #[tool(
        description = "Sets what is in a mix, how loud, and where it plays, once the user agrees. Whoever listens there hears it. Can be undone."
    )]
    async fn set_mix(&self, Parameters(p): Parameters<SetMix>, context: Context) -> Reply {
        let place = Place::Mix(p.mix_id);
        let (mix, title) = self.mixer_part(&place).await?;
        let mixer = self.engine.call("channels.list", Value::Null).await?;
        let mut patch = Map::new();
        let mut details = Vec::new();
        if let Some(new) = &p.name {
            let new = name(new)?;
            details.push(format!("Name: \"{}\"", plain(&new, 40)));
            patch.insert("name".into(), json!(new));
        }
        if let Some(muted) = p.muted {
            details.push(if muted { "Mutes it" } else { "Unmutes it" }.into());
            patch.insert("muted".into(), json!(muted));
        }
        if let Some(mic) = p.mic {
            fraction("mic", mic)?;
            details.push(format!(
                "Your microphone from {} to {}",
                percent(&mix["mic"]),
                percent(&json!(mic))
            ));
            patch.insert("mic".into(), json!(mic));
        }
        if let Some(levels) = &p.levels {
            for (id, level) in levels {
                fraction("a level", *level)?;
                let channel = mixer["channels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|c| c["id"] == json!(id))
                    .and_then(|c| c["name"].as_str())
                    .ok_or_else(|| format!("there is no channel {id:?}; see get_mixer"))?;
                details.push(format!(
                    "{} from {} to {}",
                    plain(channel, 40),
                    percent(&mix["levels"][id]),
                    percent(&json!(level))
                ));
            }
            patch.insert("levels".into(), json!(levels));
        }
        if let Some(outputs) = &p.outputs {
            let mut named = Vec::new();
            for id in outputs {
                let device = self.output_name(id).await?;
                details.push(format!("Plays on: {device}"));
                named.push(json!({ "deviceId": id, "deviceName": device }));
            }
            if named.is_empty() {
                details.push("Plays nowhere".into());
            }
            patch.insert("outputs".into(), json!(named));
        }
        if details.is_empty() {
            return Err("say what to change".into());
        }
        details.push("Whoever listens where it plays hears this.".into());
        self.change_settings(
            &context,
            Wanted {
                tool: "set_mix",
                what: format!("change the mix \"{title}\""),
                details,
                place,
                patch,
                base: None,
            },
        )
        .await
    }

    #[tool(description = "Removes a mix of the user's for good, once they agree.")]
    async fn remove_mix(&self, Parameters(p): Parameters<MixId>, context: Context) -> Reply {
        let (_, name) = self.mixer_part(&Place::Mix(p.mix_id.clone())).await?;
        let details = vec!["Whoever listens to it hears nothing from then on.".into()];
        self.change(
            &context,
            "remove_mix",
            &format!("remove the mix \"{name}\""),
            details,
            "mixes.remove",
            json!({ "id": p.mix_id }),
        )
        .await?;
        reply(json!({ "removed": p.mix_id }))
    }

    #[tool(
        description = "Changes how yap runs audio: preset, buffers, exclusive mode, ASIO, inputs and what the user hears of themselves, once they agree. Sound stops for a moment. Can be undone."
    )]
    async fn set_audio_options(
        &self,
        Parameters(mut p): Parameters<AudioOptions>,
        context: Context,
    ) -> Reply {
        if p.margin_ms.is_some_and(|m| !(0.0..=50.0).contains(&m)) {
            return Err("marginMs must be from 0 to 50".into());
        }
        if let Some(driver) = &p.asio_driver {
            let known = self.engine.call("asio.drivers", Value::Null).await?;
            let there = known["drivers"].as_array();
            if !there.is_some_and(|d| d.contains(&json!(driver))) {
                return Err("there is no such driver; see list_asio_drivers".into());
            }
        }
        let options = p.low_latency.is_some()
            || p.exclusive_capture.is_some()
            || p.exclusive_render.is_some()
            || p.asio.is_some()
            || p.margin_ms.is_some();
        if options && p.engine_preset == Some(Preset::Auto) {
            return Err("with the preset auto, yap chooses these options itself".into());
        }
        if options {
            // The engine would do so by itself; named, an undo has it too.
            p.engine_preset = Some(Preset::Custom);
        }
        let mut now = Place::Audio.look(&self.engine).await?;
        if now["enginePreset"].is_null() {
            // Settings from before there were presets.
            let settings: AudioSettings =
                serde_json::from_value(now.clone()).map_err(|e| e.to_string())?;
            now["enginePreset"] = json!(match settings.preset() {
                EnginePreset::Auto => "auto",
                EnginePreset::Custom => "custom",
            });
        }
        let patch = map(json!(p));
        let word = |v: &Value| match v {
            Value::Null => "not set".into(),
            Value::String(s) => plain(s, 60),
            v => v.to_string(),
        };
        let mut details: Vec<String> = patch
            .iter()
            .filter(|(key, value)| now[key.as_str()] != **value)
            .map(|(key, value)| format!("{key}: from {} to {}", word(&now[key]), word(value)))
            .collect();
        if details.is_empty() {
            return Err("that is how it is already, or nothing was given".into());
        }
        details.push("Your sound stops for a moment, and dropouts are possible.".into());
        self.change_settings(
            &context,
            Wanted {
                tool: "set_audio_options",
                what: "change how yap runs your audio".into(),
                details,
                place: Place::Audio,
                patch,
                base: None,
            },
        )
        .await
    }
}
