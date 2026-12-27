//! The controller's side of "Tune my voice" (`voice.*`): a short recording of
//! the plain microphone, a suggestion for it, and both versions to compare.
//!
//! The recording and what is made of it stay in memory here. No request gives
//! sound out, nothing is written to disk, and all of it goes when the page is
//! closed or was left alone for [`KEPT`].

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use micchain_core::analysis::Analyzer;
use micchain_core::chain::ChainConfig;
use micchain_core::mix::{Bus, resample};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::Instant;
use yap_voice::Clip;
use yap_voice::advise::{Goal, Strength};

use super::{Command, Controller, SoundCheckRequest, SoundCheckState};
use crate::voice_work::{self, Job, LONGEST_S, Problem, Worked};
use crate::{info, warn};

pub const DEFAULT_SECONDS: f32 = 12.0;
const SHORTEST_S: f32 = 3.0;
/// How long a recording is kept after the last request about it. The app asks
/// every few seconds while its page is open.
const KEPT: Duration = Duration::from_secs(60);
/// More time than sound by this much means that some of it was missed.
const LATE: Duration = Duration::from_millis(250);

/// What a `voice.*` request asks for.
#[derive(Debug)]
pub enum VoiceRequest {
    /// Record this many seconds of the microphone before its effects.
    Record(f32),
    /// Use this sound, from a file the user chose, in place of a recording.
    Open(Clip),
    State,
    Suggest(Goal, Strength),
    /// Play the versions on the monitor, the second one if true.
    Play(bool),
    /// Switch between them while they play.
    Compare(bool),
    Stop,
    Forget,
}

/// What `voice.*` replies. Numbers and words, never sound.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceState {
    /// `empty`, `recording`, `ready`, `working` or `tuned`.
    pub phase: &'static str,
    /// The recording's length, or what it will be.
    pub seconds: f64,
    /// How far recording is, in seconds.
    pub position: f64,
    /// The loudest moment so far, in dBFS; `None` before any sound.
    pub peak_db: Option<f32>,
    /// The outline of what there is so far, until the report has it. As many
    /// points as fill `seconds` make the whole drawing.
    pub wave: Vec<f32>,
    pub problem: Option<Problem>,
    /// The suggestion, once there is one.
    #[serde(serialize_with = "shared")]
    pub report: Option<Arc<Value>>,
    /// Whether the tuned version is heard, or would be.
    pub tuned: bool,
    /// How the playback goes, once these versions were played.
    pub playback: Option<SoundCheckState>,
}

fn shared<S: serde::Serializer>(value: &Option<Arc<Value>>, to: S) -> Result<S::Ok, S::Error> {
    value.as_deref().serialize(to)
}

struct Sample {
    rate: u32,
    mono: Vec<f32>,
    peak: f32,
    wave: Vec<f32>,
}

pub(super) struct Voice {
    /// The engine's own program, for the worker; `None` works in place.
    engine: Option<PathBuf>,
    recording_since: Option<Instant>,
    sample: Option<Sample>,
    made: Option<Worked>,
    report: Option<Arc<Value>>,
    problem: Option<Problem>,
    /// The job under way, and how to end it.
    job: Option<(u64, Arc<AtomicBool>)>,
    jobs: u64,
    tuned: bool,
    /// The sound check that runs, or ran last, plays these versions.
    pub(super) playing: bool,
    asked: Instant,
}

fn decibels(peak: f32) -> Option<f32> {
    (peak > 0.0).then(|| 20.0 * peak.log10())
}

impl Voice {
    pub fn new(engine: Option<PathBuf>) -> Self {
        Self {
            engine,
            recording_since: None,
            sample: None,
            made: None,
            report: None,
            problem: None,
            job: None,
            jobs: 0,
            tuned: true,
            playing: false,
            asked: Instant::now(),
        }
    }

    /// Lets go of the recording and everything made of it.
    fn clear(&mut self) {
        if let Some((_, cancel)) = self.job.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.recording_since = None;
        self.sample = None;
        self.made = None;
        self.report = None;
        self.problem = None;
        self.tuned = true;
    }

    fn holds_something(&self) -> bool {
        self.recording_since.is_some() || self.sample.is_some() || self.problem.is_some()
    }

    /// When to let go of it if nobody asks again.
    pub fn forget_at(&self) -> Option<Instant> {
        self.holds_something().then(|| self.asked + KEPT)
    }

    fn give_up(&mut self, title: &str, detail: &str) {
        self.recording_since = None;
        self.problem = Some(Problem::new(title, detail));
    }

    /// The microphone path closed.
    pub fn audio_stopped(&mut self) {
        if self.recording_since.is_some() {
            self.give_up(
                "The recording stopped",
                "The microphone was closed before it was done. Record again.",
            );
        }
    }

    /// Moves a recording along; called about 30 times a second.
    pub fn step(&mut self, analyzer: &mut Analyzer, now: Instant) {
        let Some(since) = self.recording_since else {
            return;
        };
        let Some(dry) = analyzer.dry() else {
            // The path was opened anew in between.
            self.audio_stopped();
            return;
        };
        let length = Duration::from_secs_f64(dry.wanted as f64 / f64::from(analyzer.rate()));
        let late = now.duration_since(since) > length + LATE;
        if !late && !dry.is_full() {
            return;
        }
        let rate = analyzer.rate();
        let Some(dry) = analyzer.take_dry() else {
            return;
        };
        if late {
            self.give_up(
                "The recording has gaps",
                "This PC was too busy to record without a break. Close what you don't need and record again.",
            );
            return;
        }
        self.recording_since = None;
        self.sample = Some(Sample {
            rate,
            wave: voice_work::outline(&dry.samples, dry.samples.len()),
            mono: dry.samples,
            peak: dry.peak,
        });
    }

    fn start_job(
        &mut self,
        goal: Goal,
        strength: Strength,
        chain: ChainConfig,
        done: mpsc::WeakSender<Command>,
    ) -> Result<(), String> {
        let sample = self.sample.as_ref().ok_or("record something first")?;
        let job = Job {
            rate: sample.rate,
            goal,
            strength,
            chain,
            mono: sample.mono.clone(),
        };
        if let Some((_, cancel)) = self.job.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.jobs += 1;
        self.problem = None;
        let (id, cancel) = (self.jobs, Arc::new(AtomicBool::new(false)));
        self.job = Some((id, Arc::clone(&cancel)));
        let engine = self.engine.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || match engine {
                Some(engine) => voice_work::run(&engine, &job, &cancel),
                None => voice_work::work(&job),
            })
            .await;
            let result = result.unwrap_or_else(|_| Err(Problem::broke()));
            if let Some(done) = done.upgrade() {
                let _ = done.send(Command::VoiceDone(id, Box::new(result))).await;
            }
        });
        Ok(())
    }

    /// Takes a finished job's result; false when nobody wants it any more.
    pub fn finished(&mut self, id: u64, result: Result<Worked, Problem>) -> bool {
        if self.job.as_ref().is_none_or(|(wanted, _)| *wanted != id) {
            return false;
        }
        self.job = None;
        match result {
            Ok(mut made) => {
                self.report = Some(Arc::new(made.report.take()));
                self.made = Some(made);
                self.tuned = true;
            }
            Err(problem) => {
                self.report = None;
                self.made = None;
                self.problem = Some(problem);
            }
        }
        true
    }

    fn state(&self, analyzer: Option<&Analyzer>, playback: SoundCheckState) -> VoiceState {
        let recording = self
            .recording_since
            .and(analyzer)
            .and_then(|a| a.dry().map(|dry| (dry, f64::from(a.rate()))));
        let (seconds, position, peak) = match (recording, &self.sample) {
            (Some((dry, rate)), _) => (
                dry.wanted as f64 / rate,
                dry.samples.len() as f64 / rate,
                dry.peak,
            ),
            (None, Some(s)) => {
                let seconds = s.mono.len() as f64 / f64::from(s.rate);
                (seconds, seconds, s.peak)
            }
            (None, None) => (0.0, 0.0, 0.0),
        };
        let wave = match (recording, &self.sample) {
            (Some((dry, _)), _) => voice_work::outline(&dry.samples, dry.wanted),
            (None, Some(s)) if self.report.is_none() => s.wave.clone(),
            _ => Vec::new(),
        };
        VoiceState {
            wave,
            phase: if self.recording_since.is_some() {
                "recording"
            } else if self.job.is_some() {
                "working"
            } else if self.made.is_some() {
                "tuned"
            } else if self.sample.is_some() {
                "ready"
            } else {
                "empty"
            },
            seconds,
            position,
            peak_db: decibels(peak),
            problem: self.problem.clone(),
            report: self.report.clone(),
            tuned: self.tuned,
            playback: self.playing.then_some(playback),
        }
    }
}

impl Controller {
    pub(super) async fn voice_request(
        &mut self,
        request: VoiceRequest,
    ) -> Result<VoiceState, String> {
        self.voice.asked = Instant::now();
        match request {
            VoiceRequest::Record(seconds) => {
                if self.running.is_none() {
                    return Err("start audio to record your voice".to_owned());
                }
                // What plays must not end up in the recording.
                self.sound_check_request(SoundCheckRequest::Stop).await?;
                self.voice.clear();
                let running = self.running.as_mut().ok_or("audio is not running")?;
                let analyzer = running.analyzer();
                let seconds = seconds.clamp(SHORTEST_S, LONGEST_S as f32);
                analyzer.keep_dry((seconds * analyzer.rate() as f32) as usize);
                self.voice.recording_since = Some(Instant::now());
                info!("tune my voice: recording {seconds} s");
            }
            VoiceRequest::Open(clip) => {
                self.forget_voice().await;
                let clip = clip.busiest(LONGEST_S);
                let mono = clip.mono();
                if mono.is_empty() {
                    return Err("there is no sound in this file".to_owned());
                }
                self.voice.sample = Some(Sample {
                    rate: clip.rate,
                    wave: voice_work::outline(&mono, mono.len()),
                    peak: mono.iter().fold(0.0, |m, x| m.max(x.abs())),
                    mono,
                });
            }
            VoiceRequest::State => {}
            VoiceRequest::Suggest(goal, strength) => {
                if self.voice.playing {
                    self.sound_check_request(SoundCheckRequest::Stop).await?;
                }
                self.voice.start_job(
                    goal,
                    strength,
                    self.settings.chain.clone(),
                    self.own_commands.clone(),
                )?;
            }
            VoiceRequest::Play(tuned) => {
                let made = self
                    .voice
                    .made
                    .as_ref()
                    .ok_or("there is nothing to play yet")?;
                let bus = Bus::get();
                let rate = match (&self.running, bus.rate()) {
                    (Some(_), Some(rate)) => rate,
                    _ => return Err("start audio to listen to it".to_owned()),
                };
                let fit = |sound: &[f32]| {
                    if made.rate == rate {
                        sound.to_vec()
                    } else {
                        resample(sound, made.rate, rate)
                    }
                };
                bus.compare_check(tuned);
                bus.offer_check(rate, fit(&made.before), fit(&made.after))?;
                self.sound_check.started();
                self.voice.playing = true;
                self.voice.tuned = tuned;
            }
            VoiceRequest::Compare(tuned) => {
                Bus::get().compare_check(tuned);
                self.voice.tuned = tuned;
            }
            VoiceRequest::Stop => {
                if self.voice.recording_since.is_some() {
                    self.forget_voice().await;
                } else if self.voice.playing {
                    self.sound_check_request(SoundCheckRequest::Stop).await?;
                }
            }
            VoiceRequest::Forget => self.forget_voice().await,
        }
        let playback = self.sound_check.state(&Bus::get().check());
        let analyzer = self.running.as_mut().map(|running| &*running.analyzer());
        Ok(self.voice.state(analyzer, playback))
    }

    /// Stops what goes on and lets go of the recording.
    pub(super) async fn forget_voice(&mut self) {
        if self.voice.playing {
            if let Err(error) = self.sound_check_request(SoundCheckRequest::Stop).await {
                warn!("tune my voice: {error}");
            }
            self.voice.playing = false;
        }
        if let Some(running) = &mut self.running {
            running.analyzer().take_dry();
        }
        self.voice.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use micchain_core::analysis::analysis;

    fn playback() -> SoundCheckState {
        SoundCheckState {
            phase: "idle",
            seconds: 0.0,
            position: 0.0,
            peak_db: None,
            output: None,
            error: None,
        }
    }

    fn recording(frames: usize) -> (micchain_core::analysis::AnalysisTap, Analyzer, Voice) {
        let (tap, mut analyzer) = analysis(1_000);
        analyzer.keep_dry(frames);
        let mut voice = Voice::new(None);
        voice.recording_since = Some(Instant::now());
        (tap, analyzer, voice)
    }

    #[test]
    fn a_recording_ends_by_itself_and_reports_no_sound() {
        let (mut tap, mut analyzer, mut voice) = recording(500);
        let start = Instant::now();
        tap.input(&[0.5; 600]);
        analyzer.update();
        voice.step(&mut analyzer, start + Duration::from_millis(300));
        let state = voice.state(Some(&analyzer), playback());
        assert_eq!((state.phase, state.position), ("recording", 0.3));
        // Five samples a point: three fifths of the drawing so far.
        assert_eq!(state.wave, [0.5; 60]);
        tap.input(&[0.5; 600]);
        analyzer.update();
        voice.step(&mut analyzer, start + Duration::from_millis(550));
        let state = voice.state(Some(&analyzer), playback());
        assert_eq!((state.phase, state.seconds), ("ready", 0.5));
        assert!((state.peak_db.unwrap() + 6.02).abs() < 0.01);
        assert!(serde_json::to_string(&state).unwrap().len() < 800);
        assert_eq!(voice.sample.as_ref().unwrap().mono.len(), 500);
        assert!(voice.forget_at().is_some());
        voice.clear();
        assert!(voice.forget_at().is_none() && voice.sample.is_none());
    }

    #[test]
    fn gaps_and_a_closed_microphone_end_a_recording_with_a_reason() {
        let (_tap, mut analyzer, mut voice) = recording(500);
        voice.step(&mut analyzer, Instant::now() + Duration::from_millis(900));
        assert_eq!(
            voice.problem.as_ref().unwrap().title,
            "The recording has gaps"
        );
        assert!(voice.sample.is_none() && analyzer.dry().is_none());

        let (_tap, mut analyzer, mut voice) = recording(500);
        analyzer.take_dry();
        voice.step(&mut analyzer, Instant::now());
        assert_eq!(
            voice.problem.as_ref().unwrap().title,
            "The recording stopped"
        );
        assert_eq!(voice.state(None, playback()).phase, "empty");
    }

    #[test]
    fn a_result_nobody_waits_for_is_dropped() {
        let mut voice = Voice::new(None);
        voice.job = Some((2, Arc::default()));
        let problem = || Err(Problem::new("a", "b"));
        assert!(!voice.finished(1, problem()));
        assert_eq!(voice.state(None, playback()).phase, "working");
        assert!(voice.finished(2, problem()));
        assert!(voice.problem.is_some());
        voice.job = Some((3, Arc::default()));
        voice.clear();
        assert!(!voice.finished(3, problem()));
    }
}
