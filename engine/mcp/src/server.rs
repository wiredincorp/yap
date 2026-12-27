//! The tools, and what is behind each. Every one has a name and typed
//! arguments of its own; there is none that runs a command, opens a file by
//! its path or passes a request on to the engine as it is.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use micchain_core::chain::{ChainConfig, EffectKind};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, CustomRequest,
    CustomResult, ErrorCode, Implementation, ListResourcesResult, ListToolsResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    Resource, ResourceContents, ServerCapabilities, ServerConfig, SubscribeRequestParams,
    SubscriptionFilter, Tool, UnsubscribeRequestParams,
};
use rmcp::service::{RequestContext, RoleServer, SubscriptionContext};
use rmcp::{ErrorData, ServerHandler, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use yap_voice::advise::{Goal, Strength, advise};
use yap_voice::measure::{Analysis, analyze, loudness};
use yap_voice::{Clip, catalog, picture, render};

use crate::apply::{self, Undo};
use crate::chain::{
    EffectInput, ParameterInput, ParameterSet, Proposal, from_state, parse, revision, view,
};
use crate::dialog::plain;
use crate::engine::Engine;
use crate::notify::Desk;
use crate::permission::{Ask, Gate, Granted, Question, Rule, Tier};
use crate::plugins::{Installed, Plugins, Values, check_parameters};
use crate::reverse::{Place, Step};
use crate::store::{DEMO, Store};
use crate::{dialog, new_id};

mod engine_tools;
mod window_tools;

/// Every tool and what kind it is. A test holds this against the tools there
/// are, and against `docs/mcp/coverage.json`.
pub const TOOLS: &[(&str, Tier)] = &[
    ("get_status", Tier::Read),
    ("get_chain", Tier::Read),
    ("list_effects", Tier::Read),
    ("list_plugins", Tier::Read),
    ("get_plugin_parameters", Tier::Read),
    ("list_recordings", Tier::Read),
    ("analyze_recording", Tier::Read),
    ("suggest_chain", Tier::Read),
    ("propose_chain", Tier::Read),
    ("get_proposal", Tier::Read),
    ("list_devices", Tier::Read),
    ("get_audio_settings", Tier::Read),
    ("list_presets", Tier::Read),
    ("get_preset", Tier::Read),
    ("get_mixer", Tier::Read),
    ("list_apps", Tier::Read),
    ("get_diagnostics", Tier::Read),
    ("get_history", Tier::Read),
    ("list_jobs", Tier::Read),
    ("get_job", Tier::Read),
    ("list_sounds", Tier::Read),
    ("list_hotkeys", Tier::Read),
    ("get_appearance", Tier::Read),
    ("list_plugin_shelf", Tier::Read),
    ("list_starters", Tier::Read),
    ("propose_starter", Tier::Read),
    ("read_eq_text", Tier::Read),
    ("get_delay", Tier::Read),
    ("list_cables", Tier::Read),
    ("list_asio_drivers", Tier::Read),
    ("get_plugin_health", Tier::Read),
    ("choose_recording", Tier::Preview),
    ("forget_recording", Tier::Preview),
    ("preview_chain", Tier::Preview),
    ("listen_to_preview", Tier::Preview),
    ("measure_levels", Tier::Preview),
    ("apply_chain", Tier::Edit),
    ("undo", Tier::Edit),
    ("set_plugin_parameter", Tier::Edit),
    ("set_chain_bypass", Tier::Edit),
    ("save_preset", Tier::Edit),
    ("load_preset", Tier::Edit),
    ("set_mixer_channel", Tier::Edit),
    ("set_app_volume", Tier::Edit),
    ("set_input_gain", Tier::Edit),
    ("mute_microphone", Tier::Edit),
    ("stop_sounds", Tier::Edit),
    ("rename_preset", Tier::Edit),
    ("duplicate_preset", Tier::Edit),
    ("edit_sound", Tier::Edit),
    ("duplicate_sound", Tier::Edit),
    ("arrange_sounds", Tier::Edit),
    ("set_soundboard_volume", Tier::Edit),
    ("set_appearance", Tier::Edit),
    ("use_theme", Tier::Edit),
    ("create_theme", Tier::Edit),
    ("mark_plugin", Tier::Edit),
    ("show_page", Tier::Edit),
    ("set_channel_effects", Tier::Edit),
    ("add_app_group", Tier::Edit),
    ("set_app_group", Tier::Edit),
    ("add_mix", Tier::Edit),
    ("unmute_microphone", Tier::Sensitive),
    ("set_monitoring", Tier::Sensitive),
    ("set_app_shared", Tier::Sensitive),
    ("set_devices", Tier::Sensitive),
    ("set_audio_running", Tier::Sensitive),
    ("delete_preset", Tier::Sensitive),
    ("play_sound", Tier::Sensitive),
    ("delete_sound", Tier::Sensitive),
    ("ask_for_files", Tier::Sensitive),
    ("set_hotkey", Tier::Sensitive),
    ("resume_plugins", Tier::Sensitive),
    ("set_headphone_effects", Tier::Sensitive),
    ("set_headphones", Tier::Sensitive),
    ("remove_app_group", Tier::Sensitive),
    ("set_mix", Tier::Sensitive),
    ("remove_mix", Tier::Sensitive),
    ("set_audio_options", Tier::Sensitive),
];

pub fn tier(tool: &str) -> Tier {
    TOOLS
        .iter()
        .find(|(name, _)| *name == tool)
        .map_or(Tier::Sensitive, |(_, tier)| *tier)
}

const INSTRUCTIONS: &str = "yap processes the user's microphone live on this PC. Usual order: \
get_status and get_chain; list_recordings, or choose_recording to let the user pick a dry voice \
recording; analyze_recording; suggest_chain for a starting point by fixed rules, or propose_chain with \
your own; preview_chain; listen_to_preview so the user can compare; apply_chain; undo if they don't \
like it. Nothing changes in yap before the user agrees in a window you can't answer. Name effects, \
settings and parameters only as list_effects, list_plugins and get_plugin_parameters give them. If a \
plugin isn't installed, say so and use a built-in effect or suggest the user looks for it. Measurements \
have a confidence; tell a guess from a fact. An artist's exact chain can't be known from audio. \
The user can also send you an analysis from yap. Most apps never \
hear of that by themselves, so when the user says they sent one, and at the start, look at newAnalyses in \
get_status and read it with get_job. The soundboard, hotkeys, looks and starters need yap's window open. undo takes back your last change of \
any kind; what it can't take back says so. The \
recording \"demo\" is a made-up voice for trying things.";

const MIC_CHAIN: &str = "yap://chain";
const JOBS: &str = "yap://jobs";

/// How loud a preview may turn out for it to be applied.
const LOUDEST_LUFS: f64 = -8.0;
const HIGHEST_DBTP: f64 = 0.0;
const MOST_INPUT_GAIN_DB: f64 = 12.0;

struct Preview {
    id: String,
    proposal: String,
    before: Vec<u8>,
    after: Vec<u8>,
    /// Why it must not be applied.
    unsafe_because: Option<String>,
    what: String,
}

#[derive(Default)]
struct Work {
    proposals: VecDeque<Arc<Proposal>>,
    previews: VecDeque<Arc<Preview>>,
    undos: Vec<Step>,
}

#[derive(Clone)]
pub struct YapServer {
    engine: Engine,
    plugins: Plugins,
    store: Store,
    gate: Arc<Gate>,
    work: Arc<Mutex<Work>>,
    /// One change to yap at a time.
    changing: Arc<tokio::sync::Mutex<()>>,
    /// Watches for clients that subscribe the way it was before 2026-07-28.
    watches: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
    /// The web app this is for, known by where its sign-in went. Without it,
    /// the client's own word counts.
    web_app: Option<Arc<str>>,
    /// Where it subscribes to events, and the ID it does so by.
    events: Option<(Arc<Desk>, Arc<str>)>,
    tools: ToolRouter<Self>,
}

pub struct Setup {
    pub engine: Engine,
    pub plugins: Plugins,
    pub store: Store,
    pub ask: Arc<dyn Ask>,
}

type Reply = Result<CallToolResult, String>;
type Context = RequestContext<RoleServer>;

fn reply(value: Value) -> Reply {
    Ok(CallToolResult::structured(value))
}

/// Runs work that takes a while away from the messages.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| format!("this failed inside yap-mcp: {e}"))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Nothing {}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ListEffects {
    /// Only this effect, such as "compressor". Without it, all of them.
    effect: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ListPlugins {
    /// Words in the name, vendor or category, such as "fabfilter eq".
    search: Option<String>,
    /// At most this many, up to 100. Usually 25.
    limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GetParameters {
    /// A plugin in the chain, by its instanceId from get_chain. Gives the values it has now.
    instance_id: Option<String>,
    /// Or an installed plugin that isn't, by its pluginId from list_plugins. It is loaded for a moment in a process of its own.
    plugin_id: Option<String>,
    /// Words in the title or group.
    search: Option<String>,
    /// Skip this many.
    offset: usize,
    /// At most this many, up to 200. Usually 60.
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordingId {
    /// From list_recordings, or "demo".
    recording_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalyzeRecording {
    /// From list_recordings, or "demo".
    recording_id: String,
    /// Also return a spectrogram as a picture.
    #[serde(default)]
    spectrogram: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GoalInput {
    /// Calls, streams and meetings
    ClearSpeech,
    /// Close and full, as in a podcast
    WarmVoice,
    /// Soft, with a little space
    IntimateVocal,
    /// Up front, dense and bright
    PolishedRap,
    /// Singing with room around it
    OpenSinging,
}

impl From<GoalInput> for Goal {
    fn from(goal: GoalInput) -> Self {
        match goal {
            GoalInput::ClearSpeech => Self::ClearSpeech,
            GoalInput::WarmVoice => Self::WarmVoice,
            GoalInput::IntimateVocal => Self::IntimateVocal,
            GoalInput::PolishedRap => Self::PolishedRap,
            GoalInput::OpenSinging => Self::OpenSinging,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StrengthInput {
    Subtle,
    #[default]
    Balanced,
    Bold,
}

impl From<StrengthInput> for Strength {
    fn from(strength: StrengthInput) -> Self {
        match strength {
            StrengthInput::Subtle => Self::Subtle,
            StrengthInput::Balanced => Self::Balanced,
            StrengthInput::Bold => Self::Bold,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SuggestChain {
    /// The dry recording it is for.
    recording_id: String,
    goal: GoalInput,
    #[serde(default)]
    strength: StrengthInput,
    /// Another recording of a voice alone whose broad tone it should move towards.
    #[serde(default)]
    reference_id: Option<String>,
    /// Allow about 55 ms more delay for cleaner noise suppression. Ask the user first; it matters when they hear themselves.
    #[serde(default)]
    allow_delay: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposeChain {
    /// The whole new chain in order. Effects of the current chain that aren't kept are taken out.
    effects: Vec<EffectInput>,
    /// What it is for, in one line. The user sees it.
    note: String,
    /// The revision from get_chain that the keep indexes are about.
    base_revision: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposalId {
    proposal_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Against {
    /// The recording as it is
    #[default]
    Dry,
    /// The recording through the chain yap has now
    CurrentChain,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewChain {
    proposal_id: String,
    /// The dry recording to play through it, or "demo".
    recording_id: String,
    /// What "before" is.
    #[serde(default)]
    compare_with: Against,
    /// How much of the recording, from its busiest part: 2 to 30 seconds, usually 12.
    #[serde(default)]
    seconds: Option<f64>,
    /// Also return a picture: before above, after below.
    #[serde(default)]
    spectrogram: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewId {
    preview_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetParameter {
    /// From get_chain.
    instance_id: String,
    parameter: ParameterInput,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetBypass {
    /// true: the microphone passes without any effects.
    bypassed: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresetName {
    name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavePreset {
    /// 1 to 64 characters.
    name: String,
    /// Needed when there is one of this name already.
    #[serde(default)]
    replace: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetChannel {
    /// From get_mixer.
    channel_id: String,
    /// Fader from 0 to 1, where 1 is unchanged.
    #[serde(default)]
    level: Option<f64>,
    #[serde(default)]
    muted: Option<bool>,
    /// How much of it others hear, from 0 to 1.
    #[serde(default)]
    stream: Option<f64>,
    /// How much of it the user hears, from 0 to 1.
    #[serde(default)]
    monitor: Option<f64>,
    /// A new name of 1 to 40 characters, for a channel for apps.
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetAppVolume {
    /// From list_apps, such as "discord.exe".
    exe: String,
    /// How loud yap takes it in, from 0 to 1. Not its volume in Windows.
    volume: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetAppShared {
    /// From list_apps.
    exe: String,
    /// true: others hear this app along with the microphone.
    shared: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetInputGain {
    /// Gain before the effects, from -60 to 12 dB.
    gain_db: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetMonitoring {
    /// true: the user hears their own microphone.
    enabled: bool,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SetDevices {
    /// The microphone, by its ID from list_devices.
    microphone: Option<String>,
    /// Where others hear it from, usually a virtual cable.
    output: Option<String>,
    /// Where the user hears themselves.
    monitor: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetRunning {
    running: bool,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GetHistory {
    /// At most this many, up to 100. Usually 20.
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobId {
    job_id: String,
}

fn matches(search: Option<&str>, text: &str) -> bool {
    let text = text.to_lowercase();
    search
        .unwrap_or_default()
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// Installed plugins that could stand in for the effects a chain has.
fn alternatives(chain: &ChainConfig, installed: &[Installed]) -> Value {
    let mut out = serde_json::Map::new();
    for (kind, words) in [
        (EffectKind::Equalizer, "eq"),
        (EffectKind::Compressor, "dynamics"),
        (EffectKind::NoiseSuppression, "restoration"),
        (EffectKind::Saturation, "distortion"),
        (EffectKind::Reverb, "reverb"),
        (EffectKind::Delay, "delay"),
    ] {
        if !chain.effects.iter().any(|e| e.kind == kind) {
            continue;
        }
        let found: Vec<Value> = installed
            .iter()
            .filter(|p| {
                p.sub_categories
                    .to_lowercase()
                    .split('|')
                    .any(|c| c == words)
            })
            .take(5)
            .map(Installed::view)
            .collect();
        if let (false, Some(effect)) = (found.is_empty(), catalog::effect_of(kind)) {
            out.insert(effect.id.into(), json!(found));
        }
    }
    Value::Object(out)
}

/// The numbers that tell before from after.
fn brief(a: &Analysis) -> Value {
    json!({
        "lufs": a.level.integrated_lufs, "truePeakDbtp": a.level.true_peak_dbtp,
        "spreadDb": a.dynamics.spread_db, "noiseFloorDbfs": a.noise.floor_dbfs,
        "sibilanceDb": a.sibilance.level_db,
        "toneDb": a.tone.iter().map(|b| (b.name.to_owned(), json!(b.db))).collect::<serde_json::Map<_, _>>(),
    })
}

impl YapServer {
    pub fn new(setup: Setup) -> Self {
        let gate = Gate::new(setup.store.policy_file(), setup.ask);
        Self {
            engine: setup.engine,
            plugins: setup.plugins,
            store: setup.store,
            gate: Arc::new(gate),
            work: Arc::default(),
            changing: Arc::default(),
            watches: Arc::default(),
            web_app: None,
            events: None,
            tools: Self::every_tool(),
        }
    }

    fn every_tool() -> ToolRouter<Self> {
        Self::tool_router() + Self::window_tools() + Self::engine_tools()
    }

    /// For one web app: its own proposals, undo and grants, and fewer tools.
    pub fn for_web_app(&self, app: &str, events: Option<(Arc<Desk>, Arc<str>)>) -> Self {
        Self {
            gate: Arc::new(self.gate.for_web_app()),
            work: Arc::default(),
            watches: Arc::default(),
            web_app: Some(app.into()),
            events,
            ..self.clone()
        }
    }

    pub fn paused(&self) -> bool {
        self.gate.policy().is_ok_and(|p| p.paused)
    }

    fn client(&self, context: &Context) -> String {
        match (&self.web_app, context.client_info()) {
            (Some(app), _) => format!("{app} on the web"),
            (None, Some(info)) => info.name,
            (None, None) => "unknown".into(),
        }
    }

    pub fn tool_list(&self) -> Vec<Tool> {
        self.tools
            .list_all()
            .into_iter()
            .map(|mut tool| {
                let kind = tier(&tool.name);
                let hints = rmcp::model::ToolAnnotations::new()
                    .read_only(kind <= Tier::Preview)
                    .destructive(kind == Tier::Sensitive)
                    .open_world(false);
                tool.annotations = Some(hints);
                tool
            })
            .collect()
    }

    fn with<T>(&self, f: impl FnOnce(&mut Work) -> T) -> T {
        f(&mut self.work.lock().unwrap_or_else(|e| e.into_inner()))
    }

    async fn chain(&self) -> Result<ChainConfig, String> {
        from_state(&self.engine.state().await?)
    }

    fn proposal(&self, id: &str) -> Result<Arc<Proposal>, String> {
        self.with(|w| w.proposals.iter().find(|p| p.id == id).cloned())
            .ok_or_else(|| {
                "there is no such proposal; only the last 20 of this session are kept".into()
            })
    }

    fn keep(&self, proposal: Proposal) -> Arc<Proposal> {
        let proposal = Arc::new(proposal);
        self.with(|w| {
            w.proposals.push_front(Arc::clone(&proposal));
            w.proposals.truncate(20);
        });
        proposal
    }

    async fn clip(&self, id: &str) -> Result<Clip, String> {
        let (store, id) = (self.store.clone(), id.to_owned());
        aside(move || store.clip(&id)).await?
    }

    /// Asks, if it has to. `what` completes "Let an AI agent ...?".
    async fn permit(
        &self,
        context: &Context,
        tool: &str,
        what: &str,
        details: Vec<String>,
    ) -> Result<Granted, String> {
        let question = Question {
            client: self.client(context),
            title: format!("Let an AI agent {what}?"),
            details,
            can_last: true,
        };
        let granted = self.gate.pass(tool, tier(tool), question).await;
        if let Err(why) = &granted {
            self.log(context, tool, what, json!({ "refused": why }));
        }
        granted
    }

    fn log(&self, context: &Context, tool: &str, what: &str, more: Value) {
        let client = plain(&self.client(context), 60);
        let mut entry = json!({ "client": client, "tool": tool, "what": what });
        if let (Some(entry), Some(more)) = (entry.as_object_mut(), more.as_object()) {
            entry.extend(more.clone());
        }
        self.store.remember(entry);
    }

    /// One request to the engine behind a question, then a line of history.
    async fn change(
        &self,
        context: &Context,
        tool: &str,
        what: &str,
        details: Vec<String>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let granted = self.permit(context, tool, what, details).await?;
        let _one = self.changing.lock().await;
        let result = self.engine.call(method, params).await;
        let error = result.as_ref().err().map(ToString::to_string);
        self.log(
            context,
            tool,
            what,
            json!({ "granted": granted, "error": error }),
        );
        Ok(result?)
    }

    /// Plays a chain over a recording, here or in the plugins' own process.
    async fn play(
        &self,
        clip: Clip,
        chain: ChainConfig,
        values: Values,
    ) -> Result<(Clip, render::Cost, bool), String> {
        let chain = ChainConfig {
            bypassed: false,
            ..chain
        };
        if chain
            .effects
            .iter()
            .any(|e| e.enabled && e.kind == EffectKind::Plugin)
        {
            let played = self.plugins.render(&clip, &chain, values).await?;
            return Ok((played.clip, played.cost, true));
        }
        let rendered = aside(move || render::render(&clip, &chain)).await??;
        Ok((rendered.clip, rendered.cost, false))
    }

    /// What the plugins of a chain are set to in yap now, with a proposal's
    /// values over it, to set up copies of them for a preview.
    async fn values(
        &self,
        chain: &ChainConfig,
        proposal: Option<&Proposal>,
    ) -> Result<Values, String> {
        let mut values = Values::new();
        for effect in chain
            .effects
            .iter()
            .filter(|e| e.enabled && e.kind == EffectKind::Plugin)
        {
            let Some(plugin) = &effect.plugin else {
                continue;
            };
            let sets = proposal.and_then(|p| p.parameters.get(&plugin.id));
            let new = proposal.is_some_and(|p| {
                !p.base
                    .effects
                    .iter()
                    .any(|e| e.plugin.as_ref().is_some_and(|b| b.id == plugin.id))
            });
            let mut list = Vec::new();
            if new {
                if let Some(sets) = sets {
                    let installed = self.plugins.find(&plugin.class_id)?;
                    check_parameters(&self.plugins.look(&installed).await?, sets)?;
                }
            } else {
                let known = self
                    .engine
                    .call("plugins.parameters", json!({ "id": plugin.id }))
                    .await?;
                let known = known["parameters"].as_array().cloned().unwrap_or_default();
                check_parameters(&known, sets.map_or(&[][..], Vec::as_slice))?;
                for p in known
                    .iter()
                    .filter(|p| p["readOnly"] != json!(true) && p["value"] != p["defaultValue"])
                {
                    if let (Some(id), Some(value)) = (p["id"].as_u64(), p["value"].as_f64()) {
                        list.push((id as u32, value));
                    }
                }
            }
            list.extend(sets.into_iter().flatten().map(|s| (s.id, s.value)));
            values.insert(plugin.id.clone(), list);
        }
        Ok(values)
    }
}

#[tool_router]
impl YapServer {
    #[tool(
        description = "Whether yap runs, what its audio is doing, and what you may do. Start here."
    )]
    async fn get_status(&self, _: Parameters<Nothing>, context: Context) -> Reply {
        let off: Vec<_> = TOOLS
            .iter()
            .filter(|(t, k)| self.gate.check(t, *k).is_err())
            .map(|t| t.0)
            .collect();
        let asks: Vec<_> = TOOLS
            .iter()
            .filter(|(t, k)| self.gate.check(t, *k) == Ok(Rule::Ask))
            .map(|t| t.0)
            .collect();
        let mut out = json!({
            "yapMcp": env!("CARGO_PKG_VERSION"),
            "permissions": { "switchedOff": off, "userIsAsked": asks, "minutesAllowed": self.gate.minutes_left() },
            "recordings": self.store.recordings().len(),
            "analysesSent": self.readable().len(),
        });
        let new = self.new_jobs(&self.client(&context));
        if !new.is_empty() {
            out["newAnalyses"] = json!({
                "jobs": new,
                "what": "The user sent these from yap and you have not read them. Read one with get_job if it fits what they ask.",
            });
        }
        match self.engine.connect().await {
            Err(error) => out["yap"] = json!({ "running": false, "why": error.to_string() }),
            Ok(mut session) => {
                let version = session.hello["version"].clone();
                let state = session.state().await?;
                let settings = &state["settings"];
                let chain = from_state(&state)?;
                out["yap"] = json!({
                    "running": true, "version": version, "audio": state["status"], "error": state["error"],
                    "microphoneMuted": settings["muted"], "microphone": settings["captureDeviceName"],
                    "output": settings["renderDeviceName"], "monitoring": settings["monitorEnabled"],
                    "inputGainDb": settings["gainDb"], "chainRevision": revision(&chain),
                    "effects": chain.effects.len(), "bypassed": chain.bypassed,
                    "effectDelaySamples": state["effectLatencySamples"], "pluginDelaySamples": state["pluginLatencySamples"],
                });
            }
        }
        reply(out)
    }

    #[tool(
        description = "The microphone's effect chain now: effects in order with every setting, and a revision that changes with any edit."
    )]
    async fn get_chain(&self, _: Parameters<Nothing>) -> Reply {
        let state = self.engine.state().await?;
        let mut out = view(&from_state(&state)?);
        out["plugins"] = state["plugins"].clone();
        reply(out)
    }

    #[tool(
        description = "yap's built-in effects with the ID, range, unit and default of each setting."
    )]
    async fn list_effects(&self, Parameters(p): Parameters<ListEffects>) -> Reply {
        let mut all = catalog::describe();
        if let Some(id) = p.effect {
            let found = catalog::effect(&id).ok_or_else(|| {
                let known: Vec<_> = catalog::EFFECTS.iter().map(|e| e.id).collect();
                format!("there is no effect {id:?}; there are {}", known.join(", "))
            })?;
            all["effects"]
                .as_array_mut()
                .ok_or("no effects")?
                .retain(|e| e["id"] == found.id);
            if !found.has_bands {
                all.as_object_mut().ok_or("no effects")?.remove("band");
            }
        }
        reply(all)
    }

    #[tool(
        description = "VST3 and VST2 plugins installed on this PC, as yap last found them. If one isn't here, it isn't installed."
    )]
    async fn list_plugins(&self, Parameters(p): Parameters<ListPlugins>) -> Reply {
        let all = self.plugins.installed()?;
        let found: Vec<_> = all
            .iter()
            .filter(|i| {
                matches(
                    p.search.as_deref(),
                    &format!("{} {} {}", i.name, i.vendor, i.sub_categories),
                )
            })
            .collect();
        let limit = p.limit.unwrap_or(25).clamp(1, 100);
        reply(json!({
            "installed": all.len(), "found": found.len(),
            "plugins": found.iter().take(limit).map(|i| i.view()).collect::<Vec<_>>(),
        }))
    }

    #[tool(
        description = "A plugin's real parameters: id, title, group, value from 0 to 1, how it is shown, and its choices."
    )]
    async fn get_plugin_parameters(&self, Parameters(p): Parameters<GetParameters>) -> Reply {
        let known = match (&p.instance_id, &p.plugin_id) {
            (Some(id), None) => {
                let mut result = self
                    .engine
                    .call("plugins.parameters", json!({ "id": id }))
                    .await?;
                serde_json::from_value(result["parameters"].take()).map_err(|e| e.to_string())?
            }
            (None, Some(id)) => self.plugins.look(&self.plugins.find(id)?).await?,
            _ => return Err("give either instanceId or pluginId".into()),
        };
        let found: Vec<&Value> = known
            .iter()
            .filter(|k| k["hidden"] != json!(true) && k["readOnly"] != json!(true))
            .filter(|k| {
                let group = k["unit"].as_str().unwrap_or_default();
                matches(
                    p.search.as_deref(),
                    &format!("{} {group}", k["title"].as_str().unwrap_or_default()),
                )
            })
            .collect();
        let limit = p.limit.unwrap_or(60).clamp(1, 200);
        let shown: Vec<Value> = found
            .iter()
            .skip(p.offset)
            .take(limit)
            .map(|k| {
                let mut out = json!({ "id": k["id"], "title": k["title"], "value": k["value"],
                    "shows": k["text"], "default": k["defaultValue"] });
                for (from, to) in [("units", "units"), ("unit", "group"), ("steps", "choices")] {
                    let empty = k[from].is_null() || k[from] == json!("") || k[from] == json!([]);
                    if !empty {
                        out[to] = k[from].clone();
                    }
                }
                if k["stepCount"].as_i64().unwrap_or(0) > 0 {
                    out["stepCount"] = k["stepCount"].clone();
                }
                out
            })
            .collect();
        reply(json!({ "found": found.len(), "offset": p.offset, "parameters": shown }))
    }

    #[tool(
        description = "Recordings the user gave yap-mcp. Only their copies here can be used; they are deleted after a day."
    )]
    async fn list_recordings(&self, _: Parameters<Nothing>) -> Reply {
        reply(json!({ "recordings": self.store.recordings(),
            "demo": { "id": DEMO, "name": "A made-up voice", "seconds": 12 } }))
    }

    #[tool(
        description = "Opens a window in which the user picks a WAV recording of their voice, or closes it. Ask them for a dry one: 10 to 15 seconds, without effects."
    )]
    async fn choose_recording(&self, _: Parameters<Nothing>) -> Reply {
        let store = self.store.clone();
        let picked = aside(move || {
            dialog::pick_recording("pick a recording for the AI agent to measure")
                .map(|path| store.add_recording(&path))
        })
        .await?;
        match picked {
            None => Err("The user closed the window without picking one.".into()),
            Some(recording) => reply(json!({ "recording": recording? })),
        }
    }

    #[tool(description = "Deletes yap-mcp's copy of a recording. The user's own file stays.")]
    async fn forget_recording(&self, Parameters(p): Parameters<RecordingId>) -> Reply {
        self.store.forget_recording(&p.recording_id)?;
        reply(json!({ "deleted": p.recording_id }))
    }

    #[tool(
        description = "Measures a recording on this PC: loudness, true peak, clipping, pitch, tone, S sounds, noise and dynamics, with what stands out and how sure that is. The audio itself is not returned."
    )]
    async fn analyze_recording(&self, Parameters(p): Parameters<AnalyzeRecording>) -> Reply {
        let clip = self.clip(&p.recording_id).await?;
        let (analysis, image) = aside(move || {
            let image = p.spectrogram.then(|| picture::spectrogram(&clip, 900, 360));
            (analyze(&clip), image.transpose())
        })
        .await?;
        let mut result = CallToolResult::structured(json!(analysis));
        if let Some(png) = image? {
            result
                .content
                .push(ContentBlock::image(BASE64.encode(png), "image/png"));
            result.content.push(ContentBlock::text("Spectrogram: time to the right, 60 Hz to 16 kHz upwards on a log scale, brighter is louder over 80 dB. Dotted lines at 100, 500, 2000 and 8000 Hz."));
        }
        Ok(result)
    }

    #[tool(
        description = "A chain of built-in effects for a recording and a goal, by fixed rules and without AI: a starting point to change with propose_chain. Replaces the whole chain if applied. Changes nothing yet."
    )]
    async fn suggest_chain(&self, Parameters(p): Parameters<SuggestChain>) -> Reply {
        let clip = self.clip(&p.recording_id).await?;
        let reference = match &p.reference_id {
            Some(id) => Some(self.clip(id).await?),
            None => None,
        };
        let (goal, strength) = (Goal::from(p.goal), Strength::from(p.strength));
        let advice = aside(move || {
            let reference = reference.as_ref().map(analyze);
            advise(
                &clip,
                &analyze(&clip),
                reference.as_ref(),
                goal,
                strength,
                p.allow_delay,
            )
        })
        .await??;
        let alternatives =
            alternatives(&advice.chain, &self.plugins.installed().unwrap_or_default());
        let why = advice.steps.iter().map(|s| Some(s.why.clone())).collect();
        let base = self.chain().await?;
        let proposal = Proposal::fresh(
            base,
            advice.chain,
            why,
            format!("{} ({:?})", goal.name(), strength).to_lowercase(),
            advice.notes,
        );
        let mut out = self.keep(proposal).view();
        out["steps"] = json!(advice.steps);
        out["installedAlternatives"] = alternatives;
        reply(out)
    }

    #[tool(
        description = "Checks a chain you put together and keeps it as a proposal. Give the whole chain in order; use keep to take over effects it has now, which also keeps a plugin's own settings. Changes nothing yet."
    )]
    async fn propose_chain(&self, Parameters(p): Parameters<ProposeChain>) -> Reply {
        let base = self.chain().await?;
        if revision(&base) != p.base_revision {
            return Err(format!(
                "the chain is at revision {} now. Look at it with get_chain and try again",
                revision(&base)
            ));
        }
        let proposal = Proposal::build(base, &p.effects, plain(&p.note, 120), |id| {
            self.plugins.find(id)
        })?;
        for effect in &proposal.chain.effects {
            let Some(plugin) = &effect.plugin else {
                continue;
            };
            let Some(sets) = proposal.parameters.get(&plugin.id) else {
                continue;
            };
            let known = match self
                .engine
                .call("plugins.parameters", json!({ "id": plugin.id }))
                .await
            {
                Ok(known) => known["parameters"].as_array().cloned().unwrap_or_default(),
                Err(_) => {
                    self.plugins
                        .look(&self.plugins.find(&plugin.class_id)?)
                        .await?
                }
            };
            check_parameters(&known, sets).map_err(|e| format!("{}: {e}", plugin.name))?;
        }
        reply(self.keep(proposal).view())
    }

    #[tool(
        description = "A proposal with exactly what it would change, setting by setting, before and after."
    )]
    async fn get_proposal(&self, Parameters(p): Parameters<ProposalId>) -> Reply {
        let proposal = self.proposal(&p.proposal_id)?;
        let mut out = proposal.view();
        out["changes"] = json!(proposal.diff());
        reply(out)
    }

    #[tool(
        description = "Plays a recording through a proposal, away from the live microphone, and measures before and after at equal loudness. Needed before apply_chain. The sound stays on this PC."
    )]
    async fn preview_chain(&self, Parameters(p): Parameters<PreviewChain>) -> Reply {
        let proposal = self.proposal(&p.proposal_id)?;
        let seconds = p.seconds.unwrap_or(12.0);
        if !(2.0..=render::LONGEST_S).contains(&seconds) {
            return Err(format!("seconds must be from 2 to {}", render::LONGEST_S));
        }
        let clip = self.clip(&p.recording_id).await?.busiest(seconds);
        let values = self.values(&proposal.chain, Some(&proposal)).await?;
        let (after, cost, with_plugins) = self
            .play(clip.clone(), proposal.chain.clone(), values)
            .await?;
        let before = if p.compare_with == Against::CurrentChain {
            let values = self.values(&proposal.base, None).await?;
            self.play(clip, proposal.base.clone(), values).await?.0
        } else {
            clip
        };
        let picture = p.spectrogram;
        let made = aside(move || {
            let (a, b) = (analyze(&before), analyze(&after));
            let (even_a, even_b, matched) = render::matched(&before, &after)?;
            let image = picture.then(|| both(&even_a, &even_b)).transpose()?;
            let loud = loudness(&after).unwrap_or(-70.0);
            Ok::<_, String>((
                brief(&a),
                brief(&b),
                b.level.true_peak_dbtp,
                loud,
                render::wav(&even_a),
                render::wav(&even_b),
                matched,
                image,
            ))
        })
        .await??;
        let (a, b, peak, loud, before, after, matched, image) = made;
        let unsafe_because = if peak > HIGHEST_DBTP {
            Some(format!(
                "its peaks reach {peak:.1} dBTP; the limit is {HIGHEST_DBTP}. Lower the limiter's ceilingDb"
            ))
        } else if loud > LOUDEST_LUFS {
            Some(format!(
                "it is {loud:.1} LUFS loud; the limit is {LOUDEST_LUFS}. Lower the limiter's gainDb"
            ))
        } else {
            None
        };
        let preview = Arc::new(Preview {
            id: new_id("prev"),
            proposal: proposal.id.clone(),
            before,
            after,
            unsafe_because,
            what: proposal.note.clone(),
        });
        let mut notes = Vec::new();
        if with_plugins {
            notes.push("Plugins were set up from their parameters. What a plugin keeps outside of them, such as a loaded sample or curve, may be missing here; the live one keeps it.");
        }
        if p.recording_id == DEMO {
            notes.push("This was the made-up voice. It says little about the user's own.");
        }
        let out = json!({
            "previewId": preview.id, "proposalId": proposal.id, "before": a, "after": b,
            "matched": matched, "cost": cost, "canBeApplied": preview.unsafe_because.is_none(),
            "why": preview.unsafe_because, "notes": notes,
        });
        self.with(|w| {
            w.previews.push_front(preview);
            w.previews.truncate(4);
        });
        let mut result = CallToolResult::structured(out);
        if let Some(png) = image {
            result
                .content
                .push(ContentBlock::image(BASE64.encode(png), "image/png"));
            result.content.push(ContentBlock::text(
                "Before above, after below, equally loud. 60 Hz to 16 kHz upwards.",
            ));
        }
        Ok(result)
    }

    #[tool(
        description = "Opens a window in which the user plays before and after, equally loud, on their own speakers, and says which they prefer. Nothing plays by itself."
    )]
    async fn listen_to_preview(&self, Parameters(p): Parameters<PreviewId>) -> Reply {
        let preview = self
            .with(|w| w.previews.iter().find(|v| v.id == p.preview_id).cloned())
            .ok_or("there is no such preview; only the last 4 are kept")?;
        let liked =
            aside(move || dialog::listen(&preview.what, &preview.before, &preview.after)).await?;
        reply(json!({ "userPrefers": liked }))
    }

    #[tool(
        description = "Puts a previewed proposal into yap's live microphone chain, all of it or nothing, once the user agrees. The chain from before is kept for undo and as a preset."
    )]
    async fn apply_chain(&self, Parameters(p): Parameters<ProposalId>, context: Context) -> Reply {
        let proposal = self.proposal(&p.proposal_id)?;
        let preview = self
            .with(|w| {
                w.previews
                    .iter()
                    .find(|v| v.proposal == proposal.id)
                    .cloned()
            })
            .ok_or("preview this proposal with preview_chain first")?;
        if let Some(why) = &preview.unsafe_because {
            return Err(format!("this can't be applied: {why}"));
        }
        if revision(&self.chain().await?) != proposal.base_revision() {
            return Err("the chain was changed since this was proposed. Look at it with get_chain and propose again".into());
        }
        let mut details = proposal.summary();
        details.push(format!(
            "What the agent says it is for: \"{}\"",
            plain(&proposal.note, 120)
        ));
        details.push("Others hear the change if your microphone is live. You can undo it.".into());
        let granted = self
            .permit(
                &context,
                "apply_chain",
                "change your voice effects",
                details,
            )
            .await?;
        let _one = self.changing.lock().await;
        let result = apply::apply(&self.engine, &proposal).await;
        self.log(&context, "apply_chain", &proposal.note, json!({
            "granted": granted, "from": proposal.base_revision(), "to": revision(&proposal.chain),
            "changes": proposal.summary(), "error": result.as_ref().err(),
        }));
        let undo = result?;
        let revision = undo.after.clone();
        self.with(|w| w.undos.push(Step::Chain(undo)));
        reply(
            json!({ "applied": true, "revision": revision, "undo": "undo", "savedBeforeAs": apply::SAFETY_PRESET,
            "bypassed": proposal.chain.bypassed }),
        )
    }

    #[tool(
        description = "Takes back the last change you made in this session that can be undone, whatever it was; again for the one before. If the user changed the same thing since, they are asked first."
    )]
    async fn undo(&self, _: Parameters<Nothing>, context: Context) -> Reply {
        let _one = self.changing.lock().await;
        let last = self
            .with(|w| w.undos.last().cloned())
            .ok_or("there is nothing to undo in this session")?;
        // Taking one's own change back needs no question; it is what they had.
        let untouched = last.untouched(&self.engine).await?;
        let granted = if untouched {
            json!("ownChange")
        } else {
            let details = vec![
                format!("Goes back to before \"{}\".", plain(last.what(), 120)),
                "It was changed again since then, and that would be lost.".into(),
            ];
            json!(
                self.permit(&context, "undo", "go back to an earlier setting", details)
                    .await?
            )
        };
        let result = last.back(&self.engine).await;
        self.log(
            &context,
            "undo",
            last.what(),
            json!({ "granted": granted, "error": result.as_ref().err() }),
        );
        result?;
        self.with(|w| w.undos.pop());
        let left = self.with(|w| w.undos.len());
        let mut out = json!({ "undone": last.what(), "moreToUndo": left });
        if let Step::Chain(undo) = &last {
            out["revision"] = json!(revision(&undo.before));
        }
        reply(out)
    }

    #[tool(
        description = "Sets one parameter of a plugin in the live chain, once the user agrees, and reads it back. Can be undone."
    )]
    async fn set_plugin_parameter(
        &self,
        Parameters(p): Parameters<SetParameter>,
        context: Context,
    ) -> Reply {
        let value = p.parameter.value;
        if !(0.0..=1.0).contains(&value) {
            return Err("value must be from 0 to 1".into());
        }
        let chain = self.chain().await?;
        let plugin = chain
            .effects
            .iter()
            .filter_map(|e| e.plugin.as_ref())
            .find(|i| i.id == p.instance_id)
            .ok_or("there is no such plugin in the chain; see get_chain")?;
        let known = self
            .engine
            .call("plugins.parameters", json!({ "id": plugin.id }))
            .await?;
        let known = known["parameters"].as_array().cloned().unwrap_or_default();
        let set = ParameterSet {
            id: p.parameter.id,
            title: p.parameter.title,
            value,
        };
        check_parameters(&known, std::slice::from_ref(&set))?;
        let was = known
            .iter()
            .find(|k| k["id"] == json!(set.id))
            .map(|k| k["value"].clone());
        let what = format!("{} of {}", plain(&set.title, 40), plain(&plugin.name, 40));
        let details = vec![format!(
            "{what}: from {:.3} to {value:.3} (of 0 to 1)",
            was.as_ref().and_then(Value::as_f64).unwrap_or(0.0)
        )];
        let granted = self
            .permit(&context, "set_plugin_parameter", "change a plugin", details)
            .await?;
        let _one = self.changing.lock().await;
        let result = apply::set_parameter(&self.engine, &p.instance_id, set).await;
        self.log(
            &context,
            "set_plugin_parameter",
            &what,
            json!({ "granted": granted, "from": was, "to": value, "error": result.as_ref().err() }),
        );
        let undo = result?;
        self.with(|w| w.undos.push(Step::Chain(undo)));
        reply(json!({ "from": was, "to": value }))
    }

    #[tool(description = "Switches all effects on the microphone off or on together.")]
    async fn set_chain_bypass(
        &self,
        Parameters(p): Parameters<SetBypass>,
        context: Context,
    ) -> Reply {
        let mut chain = self.chain().await?;
        if chain.bypassed == p.bypassed {
            return reply(json!({ "bypassed": p.bypassed, "changed": false }));
        }
        let what = if p.bypassed {
            "switch your voice effects off"
        } else {
            "switch your voice effects on"
        };
        let granted = self
            .permit(&context, "set_chain_bypass", what, vec![])
            .await?;
        let _one = self.changing.lock().await;
        // Whatever it became while the question was up.
        chain = self.chain().await?;
        let before = chain.clone();
        chain.bypassed = p.bypassed;
        let result = self.engine.call("chain.set", json!(chain)).await;
        self.log(
            &context,
            "set_chain_bypass",
            what,
            json!({ "granted": granted, "from": revision(&before), "to": revision(&chain),
            "error": result.as_ref().err().map(ToString::to_string) }),
        );
        reply(
            json!({ "bypassed": from_state(&result?)?.bypassed, "changed": true, "revision": revision(&chain) }),
        )
    }

    #[tool(description = "Names of the saved presets.")]
    async fn list_presets(&self, _: Parameters<Nothing>) -> Reply {
        let list = self.engine.call("presets.list", Value::Null).await?;
        reply(json!({ "presets": list["names"] }))
    }

    #[tool(description = "The effects and settings in a saved preset. Doesn't load it.")]
    async fn get_preset(&self, Parameters(p): Parameters<PresetName>) -> Reply {
        let file = self
            .engine
            .call("presets.export", json!({ "name": p.name }))
            .await?;
        let preset: Value = serde_json::from_str(file["json"].as_str().unwrap_or_default())
            .map_err(|e| e.to_string())?;
        reply(json!({ "name": preset["name"], "chain": view(&parse(&preset["chain"])?) }))
    }

    #[tool(description = "Saves the chain as it is now as a preset, once the user agrees.")]
    async fn save_preset(&self, Parameters(p): Parameters<SavePreset>, context: Context) -> Reply {
        let there = self.engine.call("presets.list", Value::Null).await?;
        let taken = there["names"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|n| n.as_str().is_some_and(|n| n.eq_ignore_ascii_case(&p.name)));
        if taken && !p.replace {
            return Err("there is a preset of this name. Choose another, or set replace if the user wants that".into());
        }
        let name = plain(&p.name, 64);
        let what = if taken {
            format!("replace the preset \"{name}\"")
        } else {
            format!("save the preset \"{name}\"")
        };
        self.change(
            &context,
            "save_preset",
            &what,
            vec![],
            "presets.save",
            json!({ "name": p.name }),
        )
        .await?;
        self.tell_presets(None, None).await;
        reply(json!({ "saved": p.name, "replaced": taken }))
    }

    #[tool(
        description = "Puts a saved preset into the live chain, once the user agrees. Can be undone."
    )]
    async fn load_preset(&self, Parameters(p): Parameters<PresetName>, context: Context) -> Reply {
        let before = self.chain().await?;
        let details = vec!["It replaces the effects you have now. You can undo it.".into()];
        let what = format!("load the preset \"{}\"", plain(&p.name, 64));
        let state = self
            .change(
                &context,
                "load_preset",
                &what,
                details,
                "presets.load",
                json!({ "name": p.name }),
            )
            .await?;
        let after = revision(&from_state(&state)?);
        self.with(|w| {
            w.undos
                .push(Step::Chain(Undo::to(before, after.clone(), what)))
        });
        reply(json!({ "loaded": p.name, "revision": after, "leftOut": state["leftOut"] }))
    }

    #[tool(description = "Deletes a saved preset for good, once the user agrees.")]
    async fn delete_preset(
        &self,
        Parameters(p): Parameters<PresetName>,
        context: Context,
    ) -> Reply {
        let what = format!("delete the preset \"{}\"", plain(&p.name, 64));
        let details = vec!["It can't be brought back.".into()];
        self.change(
            &context,
            "delete_preset",
            &what,
            details,
            "presets.delete",
            json!({ "name": p.name }),
        )
        .await?;
        self.tell_presets(None, None).await;
        reply(json!({ "deleted": p.name }))
    }

    #[tool(description = "Microphones and outputs Windows has, with the IDs set_devices takes.")]
    async fn list_devices(&self, _: Parameters<Nothing>) -> Reply {
        reply(self.engine.call("devices.list", Value::Null).await?)
    }

    #[tool(
        description = "yap's audio settings: devices, input gain, mute, monitoring, buffers and delay options."
    )]
    async fn get_audio_settings(&self, _: Parameters<Nothing>) -> Reply {
        let mut state = self.engine.state().await?;
        let mut settings = state["settings"].take();
        let headphones = parse(&settings["headphones"]["chain"])
            .map(|c| view(&c))
            .unwrap_or_default();
        settings["headphones"]["chain"] = headphones;
        if let Some(settings) = settings.as_object_mut() {
            settings.remove("chain");
        }
        reply(
            json!({ "settings": settings, "streams": state["streams"], "fallbacks": state["deviceFallbacks"] }),
        )
    }

    #[tool(description = "The mixer: channels, their levels and effects, and the user's mixes.")]
    async fn get_mixer(&self, _: Parameters<Nothing>) -> Reply {
        let mut mixer = self.engine.call("channels.list", Value::Null).await?;
        for channel in mixer["channels"].as_array_mut().into_iter().flatten() {
            channel["chain"] = parse(&channel["chain"])
                .map(|c| view(&c))
                .unwrap_or_default();
        }
        reply(mixer)
    }

    #[tool(description = "Apps yap can take sound from, whether others hear them, and how loud.")]
    async fn list_apps(&self, _: Parameters<Nothing>) -> Reply {
        let mut apps = self.engine.call("apps.list", Value::Null).await?;
        for app in apps["apps"].as_array_mut().into_iter().flatten() {
            if let Some(app) = app.as_object_mut() {
                // Has the user's folders in it.
                app.remove("path");
                if let Some(shared) = app.remove("enabled") {
                    app.insert("shared".into(), shared);
                }
                if let Some(gain) = app.remove("gain") {
                    app.insert("volume".into(), gain);
                }
            }
        }
        reply(json!({ "apps": apps["apps"] }))
    }

    #[tool(
        description = "Sets the fader, mute, name of a mixer channel, or how much of it others and the user hear, once the user agrees. Can be undone."
    )]
    async fn set_mixer_channel(
        &self,
        Parameters(p): Parameters<SetChannel>,
        context: Context,
    ) -> Reply {
        let place = Place::Channel(p.channel_id);
        let channel = place.look(&self.engine).await?;
        let mut patch = serde_json::Map::new();
        let mut details = Vec::new();
        for (key, value, what) in [
            ("level", p.level, "Fader"),
            ("stream", p.stream, "What others hear"),
            ("monitor", p.monitor, "What you hear"),
        ] {
            let Some(value) = value else { continue };
            if !(0.0..=1.0).contains(&value) {
                return Err(format!("{key} must be from 0 to 1"));
            }
            patch.insert(key.into(), json!(value));
            details.push(format!(
                "{what} from {:.0} % to {:.0} %",
                channel[key].as_f64().unwrap_or(0.0) * 100.0,
                value * 100.0
            ));
        }
        if let Some(muted) = p.muted {
            patch.insert("muted".into(), json!(muted));
            details.push(if muted { "Mutes it" } else { "Unmutes it" }.into());
        }
        if let Some(name) = &p.name {
            if channel["kind"] != "apps" {
                return Err("only channels for apps have names of the user's own".into());
            }
            let name = name.trim();
            if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
                return Err("a name has 1 to 40 characters".into());
            }
            patch.insert("name".into(), json!(name));
            details.push(format!("Name: \"{}\"", plain(name, 40)));
        }
        if details.is_empty() {
            return Err("say what to change".into());
        }
        let what = format!(
            "change the mixer channel \"{}\"",
            plain(channel["name"].as_str().unwrap_or("?"), 40)
        );
        self.change_settings(
            &context,
            engine_tools::Wanted {
                tool: "set_mixer_channel",
                what,
                details,
                place,
                patch,
                base: None,
            },
        )
        .await
    }

    async fn app(&self, exe: &str) -> Result<Value, String> {
        let apps = self.engine.call("apps.list", Value::Null).await?;
        apps["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| {
                a["exe"]
                    .as_str()
                    .is_some_and(|e| e.eq_ignore_ascii_case(exe))
            })
            .cloned()
            .ok_or_else(|| "there is no such app; see list_apps".into())
    }

    #[tool(
        description = "Sets how loud yap takes an app in, once the user agrees. Doesn't touch its volume in Windows or whether others hear it."
    )]
    async fn set_app_volume(
        &self,
        Parameters(p): Parameters<SetAppVolume>,
        context: Context,
    ) -> Reply {
        if !(0.0..=1.0).contains(&p.volume) {
            return Err("volume must be from 0 to 1".into());
        }
        let app = self.app(&p.exe).await?;
        let what = format!(
            "set the volume of {}",
            plain(app["name"].as_str().unwrap_or("an app"), 40)
        );
        let details = vec![format!(
            "From {:.0} % to {:.0} %",
            app["gain"].as_f64().unwrap_or(0.0) * 100.0,
            p.volume * 100.0
        )];
        self.change(
            &context,
            "set_app_volume",
            &what,
            details,
            "apps.set",
            json!({ "exe": app["exe"], "gain": p.volume }),
        )
        .await?;
        reply(json!({ "exe": app["exe"], "was": app["gain"], "volume": p.volume }))
    }

    #[tool(
        description = "Lets others hear an app along with the microphone, or stops that, once the user agrees."
    )]
    async fn set_app_shared(
        &self,
        Parameters(p): Parameters<SetAppShared>,
        context: Context,
    ) -> Reply {
        let app = self.app(&p.exe).await?;
        let name = plain(app["name"].as_str().unwrap_or("an app"), 40);
        let what = if p.shared {
            format!("let others hear {name}")
        } else {
            format!("stop sharing {name}")
        };
        let details = vec!["Everyone who hears your microphone hears this app too.".into()];
        let details = if p.shared { details } else { vec![] };
        self.change(
            &context,
            "set_app_shared",
            &what,
            details,
            "apps.set",
            json!({ "exe": app["exe"], "enabled": p.shared }),
        )
        .await?;
        reply(json!({ "exe": app["exe"], "shared": p.shared }))
    }

    async fn configure(
        &self,
        context: &Context,
        tool: &str,
        what: &str,
        details: Vec<String>,
        patch: Value,
    ) -> Reply {
        let state = self
            .change(
                context,
                tool,
                what,
                details,
                "audio.configure",
                patch.clone(),
            )
            .await?;
        let now: serde_json::Map<_, _> = patch
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, _)| (key.clone(), state["settings"][key].clone()))
            .collect();
        reply(json!({ "now": now }))
    }

    #[tool(
        description = "Sets the gain before the effects, up to 12 dB, once the user agrees. For a quiet microphone its own gain is better."
    )]
    async fn set_input_gain(
        &self,
        Parameters(p): Parameters<SetInputGain>,
        context: Context,
    ) -> Reply {
        if !(-60.0..=MOST_INPUT_GAIN_DB).contains(&p.gain_db) {
            return Err(format!("gainDb must be from -60 to {MOST_INPUT_GAIN_DB}"));
        }
        let state = self.engine.state().await?;
        let details = vec![format!(
            "From {:.1} dB to {:.1} dB",
            state["settings"]["gainDb"].as_f64().unwrap_or(0.0),
            p.gain_db
        )];
        self.configure(
            &context,
            "set_input_gain",
            "change your microphone's gain",
            details,
            json!({ "gainDb": p.gain_db }),
        )
        .await
    }

    #[tool(description = "Mutes the microphone in yap, once the user agrees.")]
    async fn mute_microphone(&self, _: Parameters<Nothing>, context: Context) -> Reply {
        self.configure(
            &context,
            "mute_microphone",
            "mute your microphone",
            vec![],
            json!({ "muted": true }),
        )
        .await
    }

    #[tool(
        description = "Unmutes the microphone in yap, once the user agrees. Others can hear them from then on."
    )]
    async fn unmute_microphone(&self, _: Parameters<Nothing>, context: Context) -> Reply {
        let details = vec!["Others can hear you from then on.".into()];
        self.configure(
            &context,
            "unmute_microphone",
            "unmute your microphone",
            details,
            json!({ "muted": false }),
        )
        .await
    }

    #[tool(
        description = "Lets the user hear their own microphone, or stops that, once they agree. On speakers it can howl."
    )]
    async fn set_monitoring(
        &self,
        Parameters(p): Parameters<SetMonitoring>,
        context: Context,
    ) -> Reply {
        let (what, details) = if p.enabled {
            (
                "play your microphone back to you",
                vec!["Use headphones: on speakers it can howl.".into()],
            )
        } else {
            ("stop playing your microphone back to you", vec![])
        };
        self.configure(
            &context,
            "set_monitoring",
            what,
            details,
            json!({ "monitorEnabled": p.enabled }),
        )
        .await
    }

    #[tool(
        description = "Chooses the microphone, output or monitor device, once the user agrees. A wrong output can send the microphone to the wrong place."
    )]
    async fn set_devices(&self, Parameters(p): Parameters<SetDevices>, context: Context) -> Reply {
        let list = self.engine.call("devices.list", Value::Null).await?;
        let mut patch = json!({});
        let mut details = Vec::new();
        for (id, flow, key, what) in [
            (&p.microphone, "capture", "captureDeviceId", "Microphone"),
            (
                &p.output,
                "render",
                "renderDeviceId",
                "What others hear goes to",
            ),
            (
                &p.monitor,
                "render",
                "monitorDeviceId",
                "You hear yourself on",
            ),
        ] {
            let Some(id) = id else { continue };
            let device = list["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|d| d["id"] == json!(id) && d["flow"] == flow)
                .ok_or_else(|| format!("there is no {flow} device {id:?}; see list_devices"))?;
            patch[key] = json!(id);
            details.push(format!(
                "{what}: {}",
                plain(device["name"].as_str().unwrap_or("?"), 80)
            ));
        }
        if details.is_empty() {
            return Err("give a microphone, output or monitor".into());
        }
        self.configure(
            &context,
            "set_devices",
            "change your audio devices",
            details,
            patch,
        )
        .await
    }

    #[tool(description = "Starts or stops yap's microphone path, once the user agrees.")]
    async fn set_audio_running(
        &self,
        Parameters(p): Parameters<SetRunning>,
        context: Context,
    ) -> Reply {
        let (what, method) = if p.running {
            ("start your microphone in yap", "audio.start")
        } else {
            ("stop your microphone in yap", "audio.stop")
        };
        let state = self
            .change(
                &context,
                "set_audio_running",
                what,
                vec![],
                method,
                Value::Null,
            )
            .await?;
        reply(json!({ "audio": state["status"], "error": state["error"] }))
    }

    #[tool(description = "Stops every sound of the soundboard, once the user agrees.")]
    async fn stop_sounds(&self, _: Parameters<Nothing>, context: Context) -> Reply {
        self.change(
            &context,
            "stop_sounds",
            "stop the sounds that are playing",
            vec![],
            "sounds.stop",
            json!({}),
        )
        .await?;
        reply(json!({ "stopped": true }))
    }

    #[tool(
        description = "yap's own report on devices, streams, delay and plugins, as text. Has no audio in it."
    )]
    async fn get_diagnostics(&self, _: Parameters<Nothing>) -> Reply {
        let report = self.engine.call("diagnostics.report", Value::Null).await?;
        let mut text = report["text"].as_str().unwrap_or_default().to_owned();
        if let Ok(home) = std::env::var("USERPROFILE") {
            text = text.replace(&home, "%USERPROFILE%");
        }
        reply(json!({ "report": text }))
    }

    #[tool(description = "What agents changed or were refused, the newest first.")]
    async fn get_history(&self, Parameters(p): Parameters<GetHistory>) -> Reply {
        reply(json!({ "history": self.store.history(p.limit.unwrap_or(20).clamp(1, 100)) }))
    }

    #[tool(
        description = "Analyses the user sent for an AI to look at, the newest first. \"new\" marks the ones you have not read."
    )]
    async fn list_jobs(&self, _: Parameters<Nothing>, context: Context) -> Reply {
        let reader = self.client(&context);
        let mut out = self.jobs();
        for job in out["jobs"].as_array_mut().into_iter().flatten() {
            let id = job["id"].as_str().unwrap_or_default();
            job["new"] = json!(!self.store.was_read(id, &reader));
        }
        reply(out)
    }

    #[tool(
        description = "One analysis the user sent: measurements, their goal, their chain's revision and the IDs of their plugins. A recordingId in it works with suggest_chain and preview_chain for a day. One sent from Tune my voice has no recording, but the chain yap suggested, as suggestedChain."
    )]
    async fn get_job(&self, Parameters(p): Parameters<JobId>, context: Context) -> Reply {
        let job = self.store.job(&p.job_id)?;
        if !self.may_read(&job) {
            return Err("the user sent this analysis to another app".into());
        }
        self.store.mark_read(&p.job_id, &self.client(&context));
        reply(job)
    }
}

/// Two spectrograms, one above the other.
fn both(before: &Clip, after: &Clip) -> Result<Vec<u8>, String> {
    picture::pair(before, after, 900, 260)
}

/// What the user sends to an agent of their own accord. Has no audio in it.
/// `to` is the one web app it is for.
pub fn make_job(
    store: &Store,
    plugins: &Plugins,
    recording: &str,
    goal: Option<Goal>,
    chain: Option<&ChainConfig>,
    to: Option<&str>,
) -> Result<Value, String> {
    let mut job = numbers(
        plugins,
        json!(analyze(&store.clip(recording)?)),
        goal,
        chain,
    )?;
    job["recordingId"] = json!(recording);
    if let Some(app) = to {
        job["sharedWith"] = json!(app);
    }
    store.add_job(job)
}

fn numbers(
    plugins: &Plugins,
    analysis: Value,
    goal: Option<Goal>,
    chain: Option<&ChainConfig>,
) -> Result<Value, String> {
    let ids: Vec<String> = plugins
        .installed()?
        .into_iter()
        .take(1000)
        .map(|p| p.class_id)
        .collect();
    Ok(json!({
        "event": crate::events::ANALYSIS_COMPLETED, "goal": goal, "analysis": analysis,
        "pluginIds": ids, "chainRevision": chain.map(revision),
    }))
}

/// What yap's window hands over when the user presses Send there.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FromWindow {
    analysis: serde_json::Map<String, Value>,
    goal: Goal,
    /// What yap itself suggested.
    suggested_chain: ChainConfig,
}

/// The most that yap's window hands over.
pub const MOST_FROM_WINDOW: usize = 64 * 1024;

/// Saves that for any agent to read. Numbers only: anything an analysis
/// doesn't have is refused, and so is a plugin with its state.
pub fn job_from_window(
    store: &Store,
    plugins: &Plugins,
    text: &[u8],
    chain: Option<&ChainConfig>,
) -> Result<Value, String> {
    const PARTS: [&str; 12] = [
        "durationS",
        "sampleRate",
        "mono",
        "level",
        "clipping",
        "noise",
        "dynamics",
        "pitch",
        "tone",
        "sibilance",
        "findings",
        "notMeasured",
    ];
    if text.len() > MOST_FROM_WINDOW {
        return Err("this is more than an analysis".into());
    }
    let sent: FromWindow =
        serde_json::from_slice(text).map_err(|e| format!("this is not an analysis: {e}"))?;
    if let Some(part) = sent.analysis.keys().find(|k| !PARTS.contains(&k.as_str())) {
        return Err(format!("an analysis has no {part:?}"));
    }
    let suggested = &sent.suggested_chain;
    suggested.validate()?;
    if suggested.effects.iter().any(|e| e.plugin.is_some()) {
        return Err("a suggestion has built-in effects only".into());
    }
    let mut job = numbers(
        plugins,
        Value::Object(sent.analysis),
        Some(sent.goal),
        chain,
    )?;
    job["suggestedChain"] = json!(suggested);
    store.add_job(job)
}

impl YapServer {
    /// One sent to a web app is not for the other web apps.
    fn may_read(&self, job: &Value) -> bool {
        match (&self.web_app, job["sharedWith"].as_str()) {
            (Some(app), Some(to)) => **app == *to,
            _ => true,
        }
    }

    /// The analyses this agent may read, the newest first, in short.
    fn readable(&self) -> Vec<Value> {
        self.store
            .jobs()
            .iter()
            .filter(|job| self.may_read(job))
            .map(|job| json!({ "id": job["id"], "createdAt": job["createdAt"], "goal": job["goal"] }))
            .collect()
    }

    fn jobs(&self) -> Value {
        json!({ "jobs": self.readable() })
    }

    /// Recent ones it has not read, for apps nobody can notify: they learn of
    /// them the next time they ask how yap is.
    fn new_jobs(&self, reader: &str) -> Vec<Value> {
        const RECENT_S: u64 = 7 * 24 * 3600;
        let since = crate::unix_seconds().saturating_sub(RECENT_S);
        let mut list = self.readable();
        list.retain(|job| {
            job["createdAt"].as_u64().is_some_and(|at| at >= since)
                && !self
                    .store
                    .was_read(job["id"].as_str().unwrap_or_default(), reader)
        });
        list.truncate(5);
        list
    }

    async fn resource(&self, uri: &str) -> Result<Value, String> {
        match uri {
            MIC_CHAIN => Ok(view(&self.chain().await?)),
            JOBS => Ok(self.jobs()),
            _ => Err("there is no such resource".into()),
        }
    }

    /// A word that changes when the resource does.
    async fn mark(&self, uri: &str) -> String {
        // yap not running is a state like any other.
        self.resource(uri).await.map_or_else(
            |e| e,
            |v| crate::short_hash(crate::canonical(&v).as_bytes(), 16),
        )
    }

    /// Calls `changed` whenever one of these resources does.
    async fn watch<F: Future<Output = bool>>(
        &self,
        uris: &[String],
        changed: impl Fn(String) -> F,
    ) {
        let mut marks = Vec::new();
        for uri in uris {
            marks.push(self.mark(uri).await);
        }
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            for (uri, mark) in uris.iter().zip(&mut marks) {
                let now = self.mark(uri).await;
                if now != *mark {
                    *mark = now;
                    if !changed(uri.clone()).await {
                        return;
                    }
                }
            }
        }
    }
}

fn known(uri: &str) -> bool {
    [MIC_CHAIN, JOBS].contains(&uri)
}

impl ServerHandler for YapServer {
    fn get_info(&self) -> ServerConfig {
        let mut can = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_resources_subscribe()
            .build();
        if self.events.is_some() {
            can.extra.insert("events".into(), json!({}));
        }
        ServerConfig::new(can)
            .with_server_info(
                Implementation::new("yap", env!("CARGO_PKG_VERSION")).with_title("yap"),
            )
            .with_instructions(INSTRUCTIONS)
    }

    /// `events/...`, for a web app while `serve --events` runs.
    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _: Context,
    ) -> Result<CustomResult, ErrorData> {
        let (Some((desk, owner)), Some(app)) = (self.events.clone(), self.web_app.clone()) else {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "there is no such method",
                None,
            ));
        };
        // Goes on if the web app stops waiting, so a window that was answered
        // late still counts when it asks again.
        let done = tokio::task::spawn_blocking(move || {
            let params = request.params.unwrap_or_default();
            desk.request(&owner, &app, &request.method, &params)
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        done.map(CustomResult::new).map_err(|e| {
            let data = Some(e.data).filter(|d| !d.is_null());
            ErrorData::new(ErrorCode(e.code), e.message, data)
        })
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: Context,
    ) -> Result<ListToolsResult, ErrorData> {
        // What is off is not offered; get_status names it.
        let broken = self.gate.policy().is_err();
        let tools = self
            .tool_list()
            .into_iter()
            .filter(|t| {
                broken || t.name == "get_status" || self.gate.check(&t.name, tier(&t.name)).is_ok()
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: Context,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        // get_status always answers, so that what is wrong can be told.
        if name != "get_status"
            && self.tools.get(&name).is_some()
            && let Err(why) = self.gate.check(&name, tier(&name))
        {
            return Ok(CallToolResult::error(vec![ContentBlock::text(why)]).into());
        }
        self.tools
            .call(ToolCallContext::new(self, request, context))
            .await
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.get(name).cloned()
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: Context,
    ) -> Result<ListResourcesResult, ErrorData> {
        let resource = |uri: &str, name: &str, about: &str| {
            Resource::new(uri, name)
                .with_description(about)
                .with_mime_type("application/json")
        };
        Ok(ListResourcesResult::with_all_items(vec![
            resource(MIC_CHAIN, "chain", "The microphone's effect chain now"),
            resource(JOBS, "jobs", "Analyses the user sent for an AI to look at"),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: Context,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if !known(&request.uri) {
            return Err(ErrorData::resource_not_found(
                "there is no such resource",
                None,
            ));
        }
        self.gate
            .check("get_chain", Tier::Read)
            .map_err(|e| ErrorData::invalid_request(e, None))?;
        let value = self
            .resource(&request.uri)
            .await
            .map_err(|e| ErrorData::internal_error(e, None))?;
        let contents = ResourceContents::text(value.to_string(), request.uri)
            .with_mime_type("application/json");
        Ok(ReadResourceResult::new(vec![contents]).into())
    }

    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        let mut accepted = requested.supported_by(&self.get_info().capabilities);
        if let Some(uris) = &mut accepted.resource_subscriptions {
            uris.retain(|uri| known(uri));
        }
        Some(accepted)
    }

    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        let uris = context
            .accepted()
            .resource_subscriptions
            .clone()
            .unwrap_or_default();
        let sink = context.sink();
        tokio::select! {
            () = self.watch(&uris, |uri| async move { sink.notify_resource_updated(uri).await.is_ok() }) => {}
            () = context.cancelled() => {}
        }
        Ok(())
    }

    #[allow(deprecated)]
    async fn subscribe(
        &self,
        request: SubscribeRequestParams,
        context: Context,
    ) -> Result<(), ErrorData> {
        if !known(&request.uri) {
            return Err(ErrorData::resource_not_found(
                "there is no such resource",
                None,
            ));
        }
        let (server, peer, uri) = (self.clone(), context.peer.clone(), request.uri.clone());
        let task = tokio::spawn(async move {
            let peer = &peer;
            server
                .watch(&[uri], |uri| async move {
                    peer.notify_resource_updated(
                        rmcp::model::ResourceUpdatedNotificationParam::new(uri),
                    )
                    .await
                    .is_ok()
                })
                .await;
        });
        let old = self
            .watches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request.uri, task.abort_handle());
        if let Some(old) = old {
            old.abort();
        }
        Ok(())
    }

    #[allow(deprecated)]
    async fn unsubscribe(
        &self,
        request: UnsubscribeRequestParams,
        _: Context,
    ) -> Result<(), ErrorData> {
        if let Some(task) = self
            .watches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&request.uri)
        {
            task.abort();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_kind_and_nothing_loose_in_its_arguments() {
        let tools = YapServer::every_tool().list_all();
        let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        let mut listed: Vec<&str> = TOOLS.iter().map(|t| t.0).collect();
        names.sort_unstable();
        listed.sort_unstable();
        assert_eq!(names, listed);
        for tool in &tools {
            assert_eq!(
                tool.input_schema.get("additionalProperties"),
                Some(&json!(false)),
                "{}",
                tool.name
            );
            let properties = tool
                .input_schema
                .get("properties")
                .cloned()
                .unwrap_or_default();
            for (name, _) in properties.as_object().into_iter().flatten() {
                let name = name.to_lowercase();
                for bad in ["path", "file", "url", "command", "state"] {
                    assert!(!name.contains(bad), "{} takes {name}", tool.name);
                }
            }
            assert!(
                tool.description
                    .as_ref()
                    .is_some_and(|d| d.len() > 20 && d.len() < 400),
                "{}",
                tool.name
            );
        }
        assert_eq!(tier("something_new"), Tier::Sensitive);
    }
}
