//! Puts a proposal into the running yap, all of it or none, and takes it back.
//!
//! The engine swaps a whole chain at once with a short crossfade, so built-in
//! effects change together. A new plugin goes in switched off, gets its
//! parameters, and is only then switched on by that same swap. Parameters of
//! plugins that are already playing are set just before it, one by one.

use std::collections::BTreeMap;
use std::time::Duration;

use micchain_core::chain::{ChainConfig, EffectKind, MAX_EFFECTS};
use serde_json::{Value, json};

use crate::chain::{ParameterSet, Proposal, from_state, revision};
use crate::engine::{Engine, Session};
use crate::plugins::check_parameters;

/// Where the chain from before is also kept, in yap's own presets.
pub const SAFETY_PRESET: &str = "Before last AI change";

/// How to go back.
#[derive(Debug, Clone)]
pub struct Undo {
    pub before: ChainConfig,
    /// The values parameters had, by plugin instance.
    values: BTreeMap<String, Vec<(u32, f64)>>,
    /// What the chain was right after.
    pub after: String,
    pub what: String,
}

impl Undo {
    /// Back to a chain whose plugins had no parameters changed.
    pub fn to(before: ChainConfig, after: String, what: String) -> Self {
        Self {
            before,
            values: BTreeMap::new(),
            after,
            what,
        }
    }
}

/// Which plugins the engine could not run, and why.
fn broken(state: &Value, chain: &ChainConfig) -> Option<String> {
    chain
        .effects
        .iter()
        .filter(|e| e.kind == EffectKind::Plugin)
        .filter_map(|e| e.plugin.as_ref())
        .find_map(|plugin| {
            let status = state["plugins"]
                .as_array()?
                .iter()
                .find(|p| p["id"] == json!(plugin.id))?;
            let error = status["error"].as_str()?;
            Some(format!("{} did not load: {error}", plugin.name))
        })
}

async fn set(session: &mut Session, chain: &ChainConfig) -> Result<Value, String> {
    Ok(session.call("chain.set", json!(chain)).await?)
}

async fn set_values(session: &mut Session, id: &str, values: &[(u32, f64)]) -> Result<(), String> {
    for (parameter, value) in values {
        session
            .call(
                "plugins.setParameter",
                json!({ "id": id, "paramId": parameter, "value": value }),
            )
            .await?;
    }
    Ok(())
}

async fn parameters(session: &mut Session, id: &str) -> Result<Vec<Value>, String> {
    let mut all = session
        .call("plugins.parameters", json!({ "id": id }))
        .await?;
    serde_json::from_value(all["parameters"].take()).map_err(|e| e.to_string())
}

fn wanted(values: &[ParameterSet]) -> Vec<(u32, f64)> {
    values.iter().map(|p| (p.id, p.value)).collect()
}

/// The values these parameters have now, checked to exist.
async fn values_now(
    session: &mut Session,
    id: &str,
    sets: &[ParameterSet],
) -> Result<Vec<(u32, f64)>, String> {
    let known = parameters(session, id).await?;
    check_parameters(&known, sets)?;
    Ok(sets
        .iter()
        .filter_map(|p| {
            let now = known
                .iter()
                .find(|k| k["id"].as_u64() == Some(u64::from(p.id)))?;
            Some((p.id, now["value"].as_f64()?))
        })
        .collect())
}

const CHANGED: &str =
    "the chain was changed since this was proposed. Look at it with get_chain and propose again";

pub async fn apply(engine: &Engine, proposal: &Proposal) -> Result<Undo, String> {
    let mut session = engine.connect().await?;
    let base = proposal.base_revision();
    if revision(&from_state(&session.state().await?)?) != base {
        return Err(CHANGED.into());
    }
    let in_base = |id: &str| {
        proposal
            .base
            .effects
            .iter()
            .any(|e| e.plugin.as_ref().is_some_and(|p| p.id == id))
    };
    // Before anything changes: does all of it exist, and what was it?
    let mut before = BTreeMap::new();
    for (id, sets) in proposal.parameters.iter().filter(|(id, _)| in_base(id)) {
        before.insert(id.clone(), values_now(&mut session, id, sets).await?);
    }
    let mut staged = proposal.base.clone();
    for effect in &proposal.chain.effects {
        if effect.kind == EffectKind::Plugin
            && effect.plugin.as_ref().is_some_and(|p| !in_base(&p.id))
        {
            let mut effect = effect.clone();
            effect.enabled = false;
            staged.effects.push(effect);
        }
    }
    let stages = staged.effects.len() > proposal.base.effects.len();
    if staged.effects.len() > MAX_EFFECTS {
        return Err(format!(
            "new plugins are set up next to the old chain, and together that is more than {MAX_EFFECTS} effects. Take something out first"
        ));
    }
    session
        .call("presets.save", json!({ "name": SAFETY_PRESET }))
        .await?;

    let undo = Undo {
        before: proposal.base.clone(),
        values: before,
        after: revision(&proposal.chain),
        what: proposal.note.clone(),
    };
    let done = put_in(
        &mut session,
        proposal,
        &undo,
        stages.then_some(&staged),
        &in_base,
    )
    .await;
    if let Err(error) = done {
        // A broken connection is a common reason to be here, so with a new one.
        let back = match engine.connect().await {
            Ok(mut session) => restore(&mut session, &undo).await,
            Err(error) => Err(error.to_string()),
        };
        return Err(match back {
            Ok(()) => format!("{error}. The chain is as it was"),
            Err(back) => format!(
                "{error}. Going back failed too ({back}); the user can load the preset \"{SAFETY_PRESET}\""
            ),
        });
    }
    Ok(undo)
}

async fn put_in(
    session: &mut Session,
    proposal: &Proposal,
    undo: &Undo,
    staged: Option<&ChainConfig>,
    in_base: &impl Fn(&str) -> bool,
) -> Result<(), String> {
    if let Some(staged) = staged {
        let state = set(session, staged).await?;
        if let Some(error) = broken(&state, staged) {
            return Err(error);
        }
        for (id, sets) in proposal.parameters.iter().filter(|(id, _)| !in_base(id)) {
            check_parameters(&parameters(session, id).await?, sets)?;
            set_values(session, id, &wanted(sets)).await?;
        }
    }
    // Loading a plugin takes a while, in which the user may have turned a knob.
    let expected = staged.map_or_else(|| proposal.base_revision(), revision);
    if revision(&from_state(&session.state().await?)?) != expected {
        return Err(CHANGED.into());
    }
    for (id, sets) in proposal.parameters.iter().filter(|(id, _)| in_base(id)) {
        set_values(session, id, &wanted(sets)).await?;
    }
    let state = set(session, &proposal.chain).await?;
    if revision(&from_state(&state)?) != undo.after {
        return Err("yap has another chain now than the one it was given".into());
    }
    if let Some(error) = broken(&state, &proposal.chain) {
        return Err(error);
    }
    for (id, sets) in &proposal.parameters {
        let still = proposal
            .chain
            .effects
            .iter()
            .any(|e| e.plugin.as_ref().is_some_and(|p| &p.id == id));
        if still {
            verify(session, id, sets).await?;
        }
    }
    Ok(())
}

/// Reads parameters back. A plugin may round to its own steps.
async fn verify(session: &mut Session, id: &str, sets: &[ParameterSet]) -> Result<(), String> {
    let mut off = None;
    for _ in 0..5 {
        let known = parameters(session, id).await?;
        off = sets.iter().find(|want| {
            known
                .iter()
                .find(|k| k["id"].as_u64() == Some(u64::from(want.id)))
                .is_none_or(|now| {
                    let steps = now["stepCount"].as_f64().unwrap_or(0.0);
                    let close = if steps > 0.0 {
                        0.5 / steps + 1e-6
                    } else {
                        0.01
                    };
                    (now["value"].as_f64().unwrap_or(-1.0) - want.value).abs() > close
                })
        });
        if off.is_none() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!(
        "the plugin did not take {:?}",
        off.map_or("a parameter", |p| p.title.as_str())
    ))
}

async fn restore(session: &mut Session, undo: &Undo) -> Result<(), String> {
    let state = set(session, &undo.before).await?;
    if revision(&from_state(&state)?) != revision(&undo.before) {
        return Err("yap did not take the old chain".into());
    }
    for (id, values) in &undo.values {
        set_values(session, id, values).await?;
    }
    Ok(())
}

/// Whether the chain is still what the change made of it.
pub async fn untouched(engine: &Engine, undo: &Undo) -> Result<bool, String> {
    Ok(revision(&from_state(&engine.state().await?)?) == undo.after)
}

pub async fn undo(engine: &Engine, undo: &Undo) -> Result<(), String> {
    restore(&mut engine.connect().await?, undo).await
}

/// Sets one parameter of a plugin that is in the chain, and says what it was.
pub async fn set_parameter(engine: &Engine, id: &str, set: ParameterSet) -> Result<Undo, String> {
    let mut session = engine.connect().await?;
    let chain = from_state(&session.state().await?)?;
    let sets = [set];
    let was = values_now(&mut session, id, &sets).await?;
    let undo = Undo {
        after: revision(&chain),
        before: chain,
        values: BTreeMap::from([(id.to_owned(), was)]),
        what: format!("{} of a plugin", sets[0].title),
    };
    set_values(&mut session, id, &wanted(&sets)).await?;
    if let Err(error) = verify(&mut session, id, &sets).await {
        restore(&mut session, &undo).await?;
        return Err(error);
    }
    Ok(undo)
}
