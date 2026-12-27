//! The work behind "Tune my voice": measure a short recording, suggest a
//! chain for it and play both versions through the effects.
//!
//! It runs in a process of its own ([`run_child`], `--tune-voice`), at low
//! priority: it takes a whole core for seconds, and neither that nor a crash
//! in it may reach the microphone. The recording goes there through a pipe
//! between the two, never through a file or the network.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use micchain_core::chain::{ChainConfig, EffectKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
use yap_voice::advise::{Goal, Strength, advise};
use yap_voice::render::{Rendered, matched, render};
use yap_voice::{Clip, catalog, measure};

/// The longest recording that is worked on.
pub const LONGEST_S: f64 = 20.0;
/// Quieter than this at its loudest is taken for silence.
const SILENCE_DB: f64 = -50.0;
/// The suggestion must stay below these.
const LOUDEST_LUFS: f64 = -8.0;
const HIGHEST_PEAK_DB: f64 = 0.0;
/// Points in the drawing of the recording.
const WAVE_POINTS: usize = 120;
const LIMIT: Duration = Duration::from_secs(90);
const MOST_JSON: usize = 4 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub rate: u32,
    pub goal: Goal,
    pub strength: Strength,
    /// The effects the microphone has now.
    pub chain: ChainConfig,
    #[serde(skip)]
    pub mono: Vec<f32>,
}

/// Why there is no suggestion, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub title: String,
    pub detail: String,
}

impl Problem {
    pub fn new(title: &str, detail: impl Into<String>) -> Self {
        Self {
            title: title.to_owned(),
            detail: detail.into(),
        }
    }

    pub fn broke() -> Self {
        Self::new(
            "yap couldn't work it out",
            "Something went wrong while it measured the recording. Your microphone is not affected. Try again.",
        )
    }
}

pub struct Worked {
    pub report: Value,
    pub rate: u32,
    /// Interleaved stereo, both as long and as loud as each other.
    pub before: Vec<f32>,
    pub after: Vec<f32>,
}

fn stereo(rate: u32, mono: &[f32]) -> Clip {
    Clip {
        rate,
        stereo: mono.iter().flat_map(|&x| [x, x]).collect(),
    }
}

/// What the suggestion is compared with: the effects there are now where they
/// can be played here, or the plain voice, and why.
fn now(clip: &Clip, chain: &ChainConfig) -> Result<(Rendered, Option<&'static str>), String> {
    let plain = || render(clip, &ChainConfig::default());
    let used = || chain.effects.iter().filter(|e| e.enabled);
    if chain.bypassed || used().next().is_none() {
        return Ok((
            plain()?,
            Some("You have no effects on, so this is your plain voice."),
        ));
    }
    if used().any(|e| e.kind == EffectKind::Plugin) {
        return Ok((
            plain()?,
            Some(
                "Your effects have a plugin, which can't be played here, so this is your plain voice.",
            ),
        ));
    }
    let rendered = render(clip, chain)?;
    if measure::loudness(&rendered.clip).is_none() {
        return Ok((
            plain()?,
            Some("Your effects leave nothing of this recording, so this is your plain voice."),
        ));
    }
    Ok((rendered, None))
}

/// Does the whole job here.
pub fn work(job: &Job) -> Result<Worked, Problem> {
    let clip = stereo(job.rate, &job.mono);
    let analysis = measure::analyze(&clip);
    let peak = analysis.level.sample_peak_dbfs;
    if peak < SILENCE_DB || analysis.level.integrated_lufs.is_none() {
        return Err(Problem::new(
            "That was mostly silence",
            format!(
                "The loudest part was {} dB. Check that the right microphone is chosen and not muted.",
                peak.max(-120.0).round()
            ),
        ));
    }
    let no = |error: String| Problem::new("yap has no suggestion for this", capital(&error));
    let advice = advise(&clip, &analysis, None, job.goal, job.strength, false).map_err(no)?;
    advice.chain.validate().map_err(no)?;
    let (before, plain) = now(&clip, &job.chain).map_err(no)?;
    let after = render(&clip, &advice.chain).map_err(no)?;
    let (was, is) = (
        measure::analyze(&before.clip),
        measure::analyze(&after.clip),
    );
    if is.level.integrated_lufs.is_none_or(|l| l > LOUDEST_LUFS)
        || is.level.true_peak_dbtp > HIGHEST_PEAK_DB
    {
        return Err(Problem::new(
            "yap has no suggestion for this",
            "What it came up with was not safe to listen to, so it was dropped. Record again a little further from the microphone.",
        ));
    }
    let (a, b, level) = matched(&before.clip, &after.clip).map_err(no)?;
    let steps: Vec<Value> = advice
        .steps
        .iter()
        .map(|step| {
            let kind = advice.chain.effects[step.effect].kind;
            json!({
                "effect": catalog::effect_of(kind).map_or("Effect", |e| e.name),
                "why": step.why,
                "at": step.effect,
            })
        })
        .collect();
    let facts = |a: &measure::Analysis, r: &Rendered| {
        json!({
            "lufs": a.level.integrated_lufs,
            "spreadDb": a.dynamics.spread_db,
            "noiseFloorDb": a.noise.floor_dbfs,
            "delayMs": r.cost.added_delay_ms,
        })
    };
    Ok(Worked {
        report: json!({
            "goal": job.goal,
            "strength": job.strength,
            "analysis": analysis,
            "chain": advice.chain,
            "steps": steps,
            "notes": advice.notes,
            "plain": plain,
            "before": facts(&was, &before),
            "after": facts(&is, &after),
            "playedAtLufs": level.lufs,
            "wave": outline(&job.mono, job.mono.len()),
        }),
        rate: job.rate,
        before: a.stereo,
        after: b.stereo,
    })
}

/// The loudest moments of `mono`, for a drawing in which `length` samples
/// fill the whole width. Far too coarse to be heard as anything.
pub fn outline(mono: &[f32], length: usize) -> Vec<f32> {
    mono.chunks(length.div_ceil(WAVE_POINTS).max(1))
        .map(|part| part.iter().fold(0.0f32, |m, x| m.max(x.abs())))
        .map(|peak| (peak * 1000.0).round() / 1000.0)
        .collect()
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    let mut out: String = first.chain(chars).collect();
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

fn put_json(out: &mut impl Write, value: &impl Serialize) -> std::io::Result<()> {
    let text = serde_json::to_vec(value)?;
    out.write_all(&(text.len() as u32).to_le_bytes())?;
    out.write_all(&text)
}

fn put_sound(out: &mut impl Write, samples: &[f32]) -> std::io::Result<()> {
    let bytes: Vec<u8> = samples.iter().flat_map(|x| x.to_le_bytes()).collect();
    out.write_all(&bytes)
}

fn get_json<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> std::io::Result<T> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > MOST_JSON {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut text = vec![0; size];
    input.read_exact(&mut text)?;
    Ok(serde_json::from_slice(&text)?)
}

/// All that is left, which may be no more than `most` samples.
fn get_sound(input: &mut impl Read, most: usize) -> std::io::Result<Vec<f32>> {
    let mut bytes = Vec::new();
    input.take(most as u64 * 4 + 1).read_to_end(&mut bytes)?;
    let (samples, rest) = bytes.as_chunks::<4>();
    let samples: Vec<f32> = samples.iter().map(|b| f32::from_le_bytes(*b)).collect();
    if !rest.is_empty() || samples.iter().any(|x| !x.is_finite()) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(samples)
}

fn most_frames(rate: u32) -> usize {
    (f64::from(rate) * (LONGEST_S + 1.0)) as usize
}

/// `--tune-voice`: one job from standard input, its result to standard output.
pub fn run_child(mut input: impl Read, mut output: impl Write) -> std::io::Result<()> {
    let mut job: Job = get_json(&mut input)?;
    if !(8_000..=384_000).contains(&job.rate) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    job.mono = get_sound(&mut input, most_frames(job.rate))?;
    match work(&job) {
        Ok(done) => {
            put_json(&mut output, &json!({ "report": done.report }))?;
            put_sound(&mut output, &done.before)?;
            put_sound(&mut output, &done.after)?;
        }
        Err(problem) => put_json(&mut output, &json!({ "problem": problem }))?,
    }
    output.flush()
}

fn read_result(mut output: impl Read, job: &Job) -> std::io::Result<Result<Worked, Problem>> {
    #[derive(Deserialize)]
    struct Answer {
        report: Option<Value>,
        problem: Option<Problem>,
    }
    let answer: Answer = get_json(&mut output)?;
    if let Some(problem) = answer.problem {
        return Ok(Err(problem));
    }
    let report = answer.report.ok_or(std::io::ErrorKind::InvalidData)?;
    let each = job.mono.len() * 2;
    let mut before = get_sound(&mut output, each * 2)?;
    if before.len() != each * 2 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let after = before.split_off(each);
    Ok(Ok(Worked {
        report,
        rate: job.rate,
        before,
        after,
    }))
}

/// Has the job done in a process of its own, started from `engine`. Blocks;
/// ends early when `cancel` is set.
pub fn run(engine: &Path, job: &Job, cancel: &AtomicBool) -> Result<Worked, Problem> {
    let mut child = Command::new(engine)
        .arg("--tune-voice")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0)
        .spawn()
        .map_err(|error| {
            crate::warn!("could not start the voice worker: {error}");
            Problem::broke()
        })?;
    let mut input = child.stdin.take().expect("stdin is piped");
    let output = child.stdout.take().expect("stdout is piped");
    let deadline = Instant::now() + LIMIT;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            // A child that ended early is noticed by its missing answer.
            let _ = put_json(&mut input, job).and_then(|()| put_sound(&mut input, &job.mono));
        });
        let answer = scope.spawn(move || read_result(output, job));
        // Killing the child ends both threads.
        while !answer.is_finished() {
            if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
                let _ = child.kill();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let answer = answer.join();
        let _ = child.kill();
        let _ = child.wait();
        match answer {
            Ok(Ok(done)) => done,
            Ok(Err(error)) => {
                if !cancel.load(Ordering::Relaxed) {
                    crate::warn!("the voice worker gave no answer: {error}");
                }
                Err(Problem::broke())
            }
            Err(_) => Err(Problem::broke()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use micchain_core::chain::{EffectConfig, PluginRef};
    use yap_voice::synth;

    fn job(mono: Vec<f32>) -> Job {
        Job {
            rate: 48_000,
            goal: Goal::ClearSpeech,
            strength: Strength::Balanced,
            chain: ChainConfig::default(),
            mono,
        }
    }

    fn voice(seconds: f64) -> Vec<f32> {
        synth::voice(48_000, seconds, &synth::Voice::default()).mono()
    }

    #[test]
    fn a_job_makes_two_equally_loud_versions_and_says_why() {
        let job = job(voice(6.0));
        // The whole way through the pipe format, without the process.
        let mut sent = Vec::new();
        put_json(&mut sent, &job).unwrap();
        put_sound(&mut sent, &job.mono).unwrap();
        let mut answer = Vec::new();
        run_child(&sent[..], &mut answer).unwrap();
        let done = read_result(&answer[..], &job).unwrap().ok().unwrap();
        assert_eq!(done.before.len(), job.mono.len() * 2);
        assert_eq!(done.after.len(), done.before.len());
        let loud = |stereo: &[f32]| {
            measure::loudness(&Clip {
                rate: 48_000,
                stereo: stereo.to_vec(),
            })
            .unwrap()
        };
        assert!((loud(&done.before) - loud(&done.after)).abs() < 0.2);
        let report = &done.report;
        let chain: ChainConfig = serde_json::from_value(report["chain"].clone()).unwrap();
        assert!(!chain.effects.is_empty());
        let steps = report["steps"].as_array().unwrap();
        assert!(!steps.is_empty());
        assert!(steps.iter().all(|s| s["why"].as_str().unwrap().len() > 5));
        assert!(report["plain"].is_string(), "there were no effects");
        assert!(report["wave"].as_array().unwrap().len() <= WAVE_POINTS);
        // Numbers only: nothing in it is long enough to be sound.
        assert!(report.to_string().len() < 40_000);
    }

    #[test]
    fn silence_and_a_plugin_are_said_plainly() {
        let quiet = work(&job(vec![0.0005; 48_000 * 4])).err().unwrap();
        assert_eq!(quiet.title, "That was mostly silence");
        assert!(quiet.detail.contains("-66 dB"), "{}", quiet.detail);
        assert!(work(&job(voice(1.0))).is_err(), "too short");

        let mut with_plugin = job(voice(4.0));
        with_plugin.chain.effects.push(EffectConfig {
            kind: EffectKind::Plugin,
            plugin: Some(PluginRef {
                path: "x.vst3".into(),
                class_id: "0".repeat(32),
                ..Default::default()
            }),
            ..Default::default()
        });
        let done = work(&with_plugin).ok().unwrap();
        assert!(done.report["plain"].as_str().unwrap().contains("plugin"));
    }

    #[test]
    fn a_broken_job_is_refused() {
        assert!(run_child(&[1, 2][..], Vec::new()).is_err());
        assert!(run_child(&[255; 64][..], Vec::new()).is_err());
        let mut odd = Vec::new();
        put_json(&mut odd, &job(vec![])).unwrap();
        odd.extend([1, 2, 3]);
        assert!(run_child(&odd[..], Vec::new()).is_err());
    }
}
