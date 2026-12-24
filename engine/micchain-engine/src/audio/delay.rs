//! The delay breakdown behind `audio.delay`: where the microphone's delay
//! comes from, part by part, so the footer's figure can be taken apart.
//!
//! The path's parts come from [`Passthrough::delay`]; the effects from the
//! chain and the latency each loaded plugin reports. Noise suppression is
//! listed even in its default mode, which adds no delay, so the list answers
//! the usual question; in inline mode it adds about 20 ms, and in high
//! quality mode (DeepFilterNet) about 55 ms.

use micchain_core::chain::{ChainConfig, EffectConfig, EffectKind, MonitorTap};
use micchain_core::passthrough::{PassthroughInfo, PathDelay};
use serde::Serialize;

/// The answer to `audio.delay`. `total_ms` is the footer's figure: the path
/// plus the effects. What it leaves out is listed in [`DelayBreakdown::converted`]
/// and, always, the receiving app's own buffer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelayBreakdown {
    pub total_ms: f32,
    /// The rate of the path, which plugin latencies are counted at.
    pub sample_rate: u32,
    #[serde(flatten)]
    pub path: PathDelay,
    /// Sum of `effects`.
    pub effects_ms: f32,
    /// The effects that run and can add delay, in chain order.
    pub effects: Vec<EffectDelay>,
    /// Windows converts the sample rate or format of the input or the output.
    /// That conversion adds delay `total_ms` does not count.
    pub converted: bool,
    /// From the microphone to the user's own headphones, once measured, while
    /// they hear themselves, with the effects they hear. A path beside `total_ms`, not a part of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_ms: Option<f32>,
    /// The effects' part of `monitor_ms`.
    #[serde(skip)]
    pub heard_effects_ms: f32,
}

/// One effect's share of the delay.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectDelay {
    pub kind: EffectKind,
    /// The plugin instance, for a plugin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub ms: f32,
    /// Its place in the chain.
    #[serde(skip)]
    index: usize,
}

/// How late a Tune's voice comes out: mostly the half period of the voice it
/// takes to move a note, so this is what it was while singing lately.
fn tune_ms(effect: &EffectConfig, usual: f32, rate: u32) -> f32 {
    usual.max(effect.delay_samples(rate) as f32 * 1000.0 / rate as f32)
}

/// What the effects add to what the user hears of themselves at `tap`.
fn heard_ms(chain: &ChainConfig, effects: &[EffectDelay], tap: MonitorTap, rate: u32) -> f32 {
    if tap == MonitorTap::MicOnly {
        return 0.0;
    }
    let slow = effects
        .iter()
        .find(|effect| effect.kind != EffectKind::Tune && effect.ms > 0.0)
        .filter(|_| tap == MonitorTap::SkipSlow)
        .map(|effect| effect.index);
    let careful = chain.careful_tune();
    let ends = slow.into_iter().chain(careful).min().unwrap_or(usize::MAX);
    let shared: f32 = effects
        .iter()
        .filter(|effect| effect.index < ends)
        .map(|effect| effect.ms)
        .sum();
    // From there on they hear their own branch, where only Tune takes time.
    let own = careful.map_or(0.0, |_| {
        effects
            .iter()
            .filter(|effect| effect.kind == EffectKind::Tune && effect.index >= ends)
            .map(|effect| {
                let mut quick = chain.effects[effect.index].clone();
                if let Some(tune) = &mut quick.tune {
                    tune.two_versions = false;
                }
                tune_ms(&quick, micchain_core::tune::usual_heard_ms(), rate)
            })
            .sum()
    });
    shared + own
}

/// Puts the breakdown together. `latency_samples` gives a loaded plugin
/// instance's reported latency; a plugin that is not loaded does not run.
pub fn breakdown(
    path: PathDelay,
    info: &PassthroughInfo,
    chain: &ChainConfig,
    tap: MonitorTap,
    latency_samples: impl Fn(&str) -> Option<u32>,
) -> DelayBreakdown {
    let rate = info.sample_rate.max(1);
    let effects: Vec<EffectDelay> = chain
        .effects
        .iter()
        .enumerate()
        .filter(|(_, effect)| !chain.bypassed && effect.enabled)
        .filter_map(|(index, effect)| match effect.kind {
            EffectKind::Plugin => {
                let plugin = effect.plugin.as_ref()?;
                let samples = latency_samples(&plugin.id)?;
                Some(EffectDelay {
                    index,
                    kind: EffectKind::Plugin,
                    id: Some(plugin.id.clone()),
                    name: if plugin.name.trim().is_empty() {
                        "Plugin".to_owned()
                    } else {
                        plugin.name.clone()
                    },
                    ms: samples as f32 * 1000.0 / rate as f32,
                })
            }
            // A sidechain with a minimum-phase filter: no delay to speak of,
            // unless it holds the voice back for RNNoise (inline) or for
            // DeepFilterNet (high quality).
            EffectKind::NoiseSuppression => Some(EffectDelay {
                index,
                kind: EffectKind::NoiseSuppression,
                id: None,
                name: "Noise suppression".to_owned(),
                ms: effect.delay_samples(rate) as f32 * 1000.0 / rate as f32,
            }),
            EffectKind::Pitch => Some(EffectDelay {
                index,
                kind: EffectKind::Pitch,
                id: None,
                name: "Pitch".to_owned(),
                ms: effect.delay_samples(rate) as f32 * 1000.0 / rate as f32,
            })
            .filter(|delay| delay.ms > 0.0),
            EffectKind::Tune => micchain_core::tune::available().then(|| EffectDelay {
                index,
                kind: EffectKind::Tune,
                id: None,
                name: "Tune".to_owned(),
                ms: tune_ms(effect, micchain_core::tune::usual_delay_ms(), rate),
            }),
            _ => None,
        })
        .collect();
    let effects_ms = effects.iter().map(|effect| effect.ms).sum();
    DelayBreakdown {
        total_ms: path.path_ms + effects_ms,
        sample_rate: info.sample_rate,
        path,
        heard_effects_ms: heard_ms(chain, &effects, tap, rate),
        effects_ms,
        effects,
        converted: !(info.capture.native_format && info.render.native_format),
        monitor_ms: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use micchain_core::chain::{EffectConfig, PluginRef};
    use micchain_core::passthrough::{DelayParts, StreamInfo};

    fn stream(native: bool) -> StreamInfo {
        StreamInfo {
            device_id: "id".into(),
            device_name: "Device".into(),
            sample_rate: 48_000,
            channels: 2,
            period_frames: 480,
            buffer_frames: 960,
            stream_latency_ms: 10.0,
            native_format: native,
            exclusive: false,
            asio_driver: None,
            asio_fallback: None,
            asio_tried: None,
            asio_buffer: None,
            exclusive_fallback: None,
            direct: None,
            direct_refused: None,
            cable_recording: None,
        }
    }

    fn info(native_output: bool) -> PassthroughInfo {
        PassthroughInfo {
            capture: stream(true),
            render: stream(native_output),
            sample_rate: 48_000,
            target_buffer_frames: 960,
        }
    }

    fn plugin(id: &str, name: &str) -> EffectConfig {
        EffectConfig {
            kind: EffectKind::Plugin,
            plugin: Some(PluginRef {
                id: id.into(),
                name: name.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn path() -> PathDelay {
        PathDelay::split(
            12.0,
            true,
            DelayParts {
                input_ms: 3.0,
                output_ms: 1.0,
                margin_ms: 1.0,
                cable: true,
                ..DelayParts::default()
            },
        )
    }

    #[test]
    fn each_running_plugin_and_noise_suppression_is_listed_in_chain_order() {
        let mut off = plugin("off", "Turned off");
        off.enabled = false;
        let chain = ChainConfig {
            bypassed: false,
            effects: vec![
                EffectConfig {
                    kind: EffectKind::NoiseSuppression,
                    ..Default::default()
                },
                plugin("limiter", "Lookahead Limiter"),
                EffectConfig::default(),
                off,
                plugin("unloaded", "Failed to load"),
                plugin("eq", ""),
            ],
        };
        let latency = |id: &str| match id {
            "limiter" => Some(480),
            "eq" | "off" => Some(48),
            _ => None,
        };
        let delay = breakdown(path(), &info(true), &chain, MonitorTap::FullChain, latency);
        let listed: Vec<(&str, f32)> = delay
            .effects
            .iter()
            .map(|effect| (effect.name.as_str(), effect.ms))
            .collect();
        assert_eq!(
            listed,
            [
                ("Noise suppression", 0.0),
                ("Lookahead Limiter", 10.0),
                ("Plugin", 1.0)
            ]
        );
        assert_eq!(delay.effects_ms, 11.0);
        assert_eq!(delay.total_ms, 23.0, "the path's 12 ms plus the effects");
        assert!(!delay.converted);
    }

    #[test]
    fn hearing_yourself_counts_only_the_effects_you_hear() {
        let chain = ChainConfig {
            bypassed: false,
            effects: vec![
                plugin("quick", "EQ"),
                plugin("slow", "Limiter"),
                plugin("slow", "B"),
            ],
        };
        let latency = |id: &str| Some(if id == "slow" { 480 } else { 0 });
        let heard = |tap| breakdown(path(), &info(true), &chain, tap, latency).heard_effects_ms;
        assert_eq!(heard(MonitorTap::FullChain), 20.0);
        assert_eq!(heard(MonitorTap::SkipSlow), 0.0);
        assert_eq!(heard(MonitorTap::MicOnly), 0.0);
    }

    #[test]
    fn a_bypassed_chain_adds_nothing_and_conversion_is_flagged() {
        let chain = ChainConfig {
            bypassed: true,
            effects: vec![plugin("limiter", "Limiter")],
        };
        let delay = breakdown(path(), &info(false), &chain, MonitorTap::FullChain, |_| {
            Some(480)
        });
        assert!(delay.effects.is_empty());
        assert_eq!(delay.total_ms, 12.0);
        assert!(delay.converted);
    }

    #[test]
    fn inline_noise_suppression_counts_its_delay() {
        let chain = ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind: EffectKind::NoiseSuppression,
                inline: true,
                ..Default::default()
            }],
        };
        let delay = breakdown(path(), &info(true), &chain, MonitorTap::FullChain, |_| None);
        assert_eq!(delay.effects.len(), 1);
        assert_eq!(delay.effects[0].ms, 20.0, "960 samples at 48 kHz");
        assert_eq!(delay.effects_ms, 20.0);
        assert_eq!(
            delay.total_ms, 32.0,
            "the path's 12 ms plus inline mode's 20"
        );
    }

    #[test]
    fn high_quality_noise_suppression_counts_its_delay() {
        let chain = ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind: EffectKind::NoiseSuppression,
                inline: true,
                high_quality: true,
                ..Default::default()
            }],
        };
        let delay = breakdown(path(), &info(true), &chain, MonitorTap::FullChain, |_| None);
        assert_eq!(delay.effects.len(), 1);
        assert_eq!(delay.effects[0].ms, 55.0, "2640 samples at 48 kHz");
        assert_eq!(
            delay.total_ms, 67.0,
            "the path's 12 ms plus high quality's 55"
        );
    }

    #[test]
    fn the_answer_names_every_part_for_the_app() {
        let chain = ChainConfig {
            bypassed: false,
            effects: vec![plugin("limiter", "Limiter")],
        };
        let json = serde_json::to_value(breakdown(
            path(),
            &info(true),
            &chain,
            MonitorTap::FullChain,
            |_| Some(96),
        ))
        .unwrap();
        for field in [
            "totalMs",
            "sampleRate",
            "pathMs",
            "measured",
            "inputMs",
            "marginMs",
            "outputBufferMs",
            "outputMs",
            "cable",
            "cableMeasured",
            "effectsMs",
            "converted",
        ] {
            assert!(json.get(field).is_some(), "{field} missing from {json}");
        }
        assert_eq!(json["effects"][0]["kind"], "plugin");
        assert_eq!(json["effects"][0]["id"], "limiter");
        assert_eq!(json["effects"][0]["ms"], 2.0);
    }
}
