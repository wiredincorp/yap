//! Plays a chain over a recording, away from any device, and makes before and
//! after equally loud so that louder can't pass for better.

use std::time::{Duration, Instant};

use micchain_core::chain::{
    ChainConfig, ChainProcessor, EffectConfig, EffectKind, MAX_BLOCK_FRAMES,
};
use serde::Serialize;

use crate::measure::{loudness, true_peak};
use crate::{Clip, db, tenth};

/// The longest that is rendered at once.
pub const LONGEST_S: f64 = 30.0;
/// Neither version is played back higher than this.
const COMPARE_PEAK_DB: f64 = -1.0;
/// How much sound a chain gets to settle on before the recording begins.
const SETTLE_S: f64 = 1.0;
/// How long the high quality model may take to load.
const MODEL_WAIT: Duration = Duration::from_secs(60);

pub struct Rendered {
    pub clip: Clip,
    pub cost: Cost,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    /// The delay the chain adds, on top of what the devices take.
    pub added_delay_ms: f64,
    /// Share of one core the chain took in this render.
    pub cpu_percent: f64,
    /// The longest block against the time there is for one, in percent.
    pub longest_block_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

/// Renders built-in effects only; a plugin in the chain is an error, since
/// passing it by would make the preview a lie.
pub fn render(clip: &Clip, chain: &ChainConfig) -> Result<Rendered, String> {
    if chain
        .effects
        .iter()
        .any(|e| e.enabled && e.kind == EffectKind::Plugin)
    {
        return Err("this chain has a plugin, which this preview can't run".into());
    }
    let mut processor = ChainProcessor::new(chain.prepare(clip.rate)?, clip.rate);
    render_with(clip, chain, &mut processor, 0)
}

/// Renders through a processor that has its plugins in place already, which
/// add `plugin_delay` samples.
pub fn render_with(
    clip: &Clip,
    chain: &ChainConfig,
    processor: &mut ChainProcessor,
    plugin_delay: u32,
) -> Result<Rendered, String> {
    if clip.frames() == 0 {
        return Err("there is no sound in it".into());
    }
    if clip.seconds() > LONGEST_S + 0.01 {
        return Err(format!("a preview is at most {LONGEST_S} seconds"));
    }
    let rate = f64::from(clip.rate);
    let delay = (chain.effect_latency_samples(clip.rate) + plugin_delay) as usize;
    // As in the engine at its usual 10 ms.
    let frames = (clip.rate as usize / 100).clamp(1, MAX_BLOCK_FRAMES);
    let block_time = frames as f64 / rate;

    // The beginning backwards runs smoothly into the beginning.
    let settle = ((SETTLE_S * rate) as usize).min(clip.frames());
    let mut lead: Vec<f32> = clip.stereo.as_chunks::<2>().0[..settle]
        .iter()
        .rev()
        .flatten()
        .copied()
        .collect();
    let deep = !chain.bypassed
        && chain
            .effects
            .iter()
            .any(|e| e.enabled && e.kind == EffectKind::NoiseSuppression && e.high_quality);
    let mut clock = Instant::now();
    // The model runs on a thread of its own that expects real time.
    let mut pace = |deep: bool| {
        if deep {
            clock += Duration::from_secs_f64(block_time);
            if let Some(wait) = clock.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
        }
    };
    if deep {
        let started = Instant::now();
        let mut quiet = vec![0.0f32; frames * 2];
        while !processor
            .high_quality_path()
            .is_some_and(|p| p.model_playing())
        {
            if started.elapsed() > MODEL_WAIT
                || processor.high_quality_path().is_some_and(|p| p.failed())
            {
                return Err("high quality noise suppression did not start".into());
            }
            quiet.fill(0.0);
            processor.process(&mut quiet);
            pace(true);
        }
    }
    for block in lead.chunks_mut(frames * 2) {
        processor.process(block);
        pace(deep);
    }
    let behind = |p: &ChainProcessor| p.high_quality_path().map_or(0, |path| path.fell_behind());
    let behind_before = behind(processor);
    let mut out = clip.stereo.clone();
    out.resize(out.len() + delay * 2, 0.0);
    let (mut total, mut longest) = (Duration::ZERO, Duration::ZERO);
    for block in out.chunks_mut(frames * 2) {
        let start = Instant::now();
        processor.process(block);
        let took = start.elapsed();
        total += took;
        longest = longest.max(took);
        pace(deep);
    }
    if out.iter().any(|x| !x.is_finite()) {
        return Err("the chain made something that is not a sound".into());
    }
    let seconds = (out.len() / 2) as f64 / rate;
    out.drain(..delay * 2);
    Ok(Rendered {
        clip: Clip { rate: clip.rate, stereo: out },
        cost: Cost {
            added_delay_ms: tenth(delay as f64 / rate * 1000.0),
            cpu_percent: (total.as_secs_f64() / seconds * 1e4).round() / 100.0,
            longest_block_percent: tenth(longest.as_secs_f64() / block_time * 100.0),
            note: (behind(processor) != behind_before).then_some(
                "This PC fell behind on high quality noise suppression, so parts of the preview used the quicker one.",
            ),
        },
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Matched {
    /// Both play at this.
    pub lufs: f64,
    pub before_gain_db: f64,
    pub after_gain_db: f64,
    /// What the chain itself did to the loudness.
    pub loudness_change_lu: f64,
}

fn turned(clip: &Clip, gain_db: f64) -> Clip {
    let gain = 10f64.powf(gain_db / 20.0) as f32;
    Clip {
        rate: clip.rate,
        stereo: clip.stereo.iter().map(|x| x * gain).collect(),
    }
}

/// Before and after at one loudness, as loud as both can be below -1 dBTP but
/// no louder than -18 LUFS.
pub fn matched(before: &Clip, after: &Clip) -> Result<(Clip, Clip, Matched), String> {
    let loud = |clip| loudness(clip).ok_or("one of them is silent, so they can't be matched");
    let (a, b) = (loud(before)?, loud(after)?);
    let room = |clip, lufs: f64| lufs + COMPARE_PEAK_DB - db(true_peak(clip));
    let target = room(before, a).min(room(after, b)).min(-18.0);
    let info = Matched {
        lufs: tenth(target),
        before_gain_db: tenth(target - a),
        after_gain_db: tenth(target - b),
        loudness_change_lu: tenth(b - a),
    };
    Ok((turned(before, target - a), turned(after, target - b), info))
}

/// A limiter with the engine's usual settings, for the end of a chain.
pub fn limiter() -> EffectConfig {
    EffectConfig {
        kind: EffectKind::Limiter,
        ceiling_db: -1.0,
        release_ms: 150.0,
        ..Default::default()
    }
}

/// 16-bit PCM, for listening.
pub fn wav(clip: &Clip) -> Vec<u8> {
    let bytes = clip.stereo.len() as u32 * 2;
    let mut out = Vec::with_capacity(bytes as usize + 44);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(clip.rate.to_le_bytes());
    out.extend((clip.rate * 4).to_le_bytes());
    out.extend(4u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for x in &clip.stereo {
        out.extend(((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth;

    fn chain(effects: Vec<EffectConfig>) -> ChainConfig {
        ChainConfig {
            bypassed: false,
            effects,
        }
    }

    #[test]
    fn an_empty_chain_gives_back_the_recording() {
        let clip = synth::voice(48_000, 3.0, &synth::Voice::default());
        let out = render(&clip, &chain(vec![])).unwrap();
        assert_eq!(out.clip.stereo, clip.stereo);
        assert_eq!(out.cost.added_delay_ms, 0.0);
    }

    /// Before and after must line up, or switching between them jumps.
    #[test]
    fn a_chain_with_delay_stays_in_step() {
        let clip = synth::voice(48_000, 5.0, &synth::Voice::default());
        let out = render(
            &clip,
            &chain(vec![EffectConfig {
                kind: EffectKind::NoiseSuppression,
                inline: true,
                range_db: -6.0,
                ..Default::default()
            }]),
        )
        .unwrap();
        assert!((19.0..22.0).contains(&out.cost.added_delay_ms));
        assert_eq!(out.clip.frames(), clip.frames());
        let (a, b) = (clip.mono(), out.clip.mono());
        let (from, to) = (48_000, 48_000 * 2);
        let alike = |shift: i32| -> f64 {
            (from..to)
                .map(|i| f64::from(a[i]) * f64::from(b[(i as i32 + shift) as usize]))
                .sum()
        };
        let best = (-1200..1200)
            .max_by(|x, y| alike(*x).total_cmp(&alike(*y)))
            .unwrap();
        assert!(best.abs() <= 30, "off by {best} samples");
    }

    #[test]
    fn before_and_after_end_up_equally_loud() {
        let clip = synth::voice(48_000, 8.0, &synth::Voice::default());
        let mut loud = limiter();
        loud.gain_db = 14.0;
        let out = render(&clip, &chain(vec![loud])).unwrap();
        let (a, b, info) = matched(&clip, &out.clip).unwrap();
        assert!(info.loudness_change_lu > 6.0, "{info:?}");
        let (la, lb) = (loudness(&a).unwrap(), loudness(&b).unwrap());
        assert!((la - lb).abs() < 0.1, "{la} and {lb}");
        assert!(db(true_peak(&a)) <= -0.9 && db(true_peak(&b)) <= -0.9);
    }

    #[test]
    fn a_plugin_is_never_quietly_left_out() {
        let clip = synth::voice(48_000, 1.0, &synth::Voice::default());
        let plugin = EffectConfig {
            kind: EffectKind::Plugin,
            plugin: Some(micchain_core::chain::PluginRef {
                path: "x.vst3".into(),
                class_id: "0".repeat(32),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(render(&clip, &chain(vec![plugin])).is_err());
        let long = Clip {
            rate: 48_000,
            stereo: vec![0.0; 48_000 * 2 * 31],
        };
        assert!(render(&long, &chain(vec![])).is_err());
    }
}
