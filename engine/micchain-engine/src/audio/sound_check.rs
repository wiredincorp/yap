//! The controller's side of a sound check (`soundCheck.*`): it turns a
//! monitor on for the playback when the user has none, decides when the take
//! plays, and gives up with a reason when it cannot.
//!
//! The audio side records and plays (`micchain_core::sound_check`); this
//! side never touches samples.

use std::time::Duration;

use micchain_core::sound_check::{CheckStatus, Phase};
use serde::Serialize;
use tokio::time::Instant;

/// How long a recorded take waits for a monitor to play on.
const MONITOR_WAIT: Duration = Duration::from_secs(4);
/// How long recording or playback may stand still before the check gives up.
const STALL: Duration = Duration::from_secs(3);

/// What a sound check needs from the controller now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Nothing,
    /// Play the take on the monitor that is attached.
    Play,
    /// Stop the check, for this reason.
    Stop(String),
}

/// The monitor as the sound check sees it.
pub(super) struct MonitorView<'a> {
    pub name: &'a str,
    /// Attached and not failed.
    pub ready: bool,
    /// It is the virtual cable yap plays into, so other apps would hear the
    /// playback (possible while the output is muted).
    pub into_cable: bool,
}

#[derive(Default)]
pub(super) struct SoundCheck {
    /// The take waits for a monitor or plays on one.
    wants_monitor: bool,
    waiting_since: Option<Instant>,
    /// The phase and position last seen, and when they last changed.
    progress: Option<(Phase, u64, Instant)>,
    /// Why the last check stopped early, unless asked to.
    error: Option<String>,
    /// The device the last take played on.
    output: Option<String>,
    /// Stopped from this side: nothing more to do until the next start, even
    /// while the audio thread has yet to see the stop.
    ended: bool,
}

/// What `soundCheck.*` replies.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundCheckState {
    /// `idle`, `recording`, `waiting` (for the monitor), `playing`, `done`
    /// or `stopped`.
    pub phase: &'static str,
    /// The take's length.
    pub seconds: f64,
    /// How far recording or playback is, in seconds.
    pub position: f64,
    /// The loudest moment recorded, in dBFS; `None` before any sound.
    pub peak_db: Option<f32>,
    /// The device the take plays on, once it plays.
    pub output: Option<String>,
    /// Why the check stopped early.
    pub error: Option<String>,
}

impl SoundCheck {
    /// Whether a monitor must run for the check.
    pub fn wants_monitor(&self) -> bool {
        self.wants_monitor
    }

    /// A new check was handed to the audio thread.
    pub fn started(&mut self) {
        *self = Self::default();
    }

    /// Stopped by request, or audio stopped: the monitor is no longer needed.
    pub fn stopped(&mut self) {
        self.wants_monitor = false;
        self.waiting_since = None;
        self.progress = None;
        self.ended = true;
    }

    /// Whether the check has work for the controller: the audio side is at
    /// it and this side has not stopped it.
    pub fn is_live(&self, status: &CheckStatus) -> bool {
        !self.ended && status.phase.is_active()
    }

    /// Stopped early for `reason`.
    pub fn failed(&mut self, reason: String) {
        self.stopped();
        self.error = Some(reason);
    }

    /// Decides what the check needs, from where the audio side is and the
    /// monitor attached now. Called about 20 times a second while audio runs.
    pub fn step(
        &mut self,
        status: &CheckStatus,
        monitor: Option<MonitorView<'_>>,
        now: Instant,
    ) -> Step {
        if !self.is_live(status) {
            self.stopped();
            return Step::Nothing;
        }
        let moved = self.progress.is_none_or(|(phase, position, _)| {
            phase != status.phase || position != status.position
        });
        if moved {
            self.progress = Some((status.phase, status.position, now));
        }
        let still_since = self.progress.map_or(now, |(_, _, at)| at);
        match status.phase {
            Phase::Recording | Phase::Playing => {
                self.wants_monitor = status.phase == Phase::Playing;
                if now.duration_since(still_since) >= STALL {
                    return Step::Stop(if status.phase == Phase::Recording {
                        "yap stopped hearing the microphone, so nothing was recorded. Start audio and try again.".to_owned()
                    } else {
                        "The playback stopped. Try the sound check again.".to_owned()
                    });
                }
                Step::Nothing
            }
            Phase::Recorded => {
                self.wants_monitor = true;
                let since = *self.waiting_since.get_or_insert(now);
                match monitor {
                    Some(monitor) if monitor.into_cable => Step::Stop(
                        "The monitor is the virtual cable, so other apps would hear the playback. Choose headphones or speakers as the monitor output in Settings › Audio.".to_owned(),
                    ),
                    Some(monitor) if monitor.ready => {
                        self.output = Some(monitor.name.to_owned());
                        Step::Play
                    }
                    _ if now.duration_since(since) >= MONITOR_WAIT => Step::Stop(
                        "There is no device to play the recording on. Choose headphones or speakers as the monitor output in Settings › Audio.".to_owned(),
                    ),
                    _ => Step::Nothing,
                }
            }
            Phase::Idle | Phase::Done | Phase::Stopped => Step::Nothing,
        }
    }

    /// The reply to `soundCheck.*`.
    pub fn state(&self, status: &CheckStatus) -> SoundCheckState {
        let phase = match status.phase {
            Phase::Idle => "idle",
            Phase::Recording => "recording",
            Phase::Recorded => "waiting",
            Phase::Playing => "playing",
            Phase::Done => "done",
            Phase::Stopped => "stopped",
        };
        let peak_db = (status.peak > 0.0).then(|| 20.0 * status.peak.log10());
        SoundCheckState {
            phase,
            seconds: status.seconds(),
            position: status.position_seconds(),
            peak_db,
            output: self.output.clone(),
            error: self
                .error
                .clone()
                .filter(|_| status.phase == Phase::Stopped),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(phase: Phase, position: u64) -> CheckStatus {
        CheckStatus {
            phase,
            position,
            frames: 480_000,
            rate: 48_000,
            peak: 0.5,
        }
    }

    fn headphones(ready: bool) -> Option<MonitorView<'static>> {
        Some(MonitorView {
            name: "Headphones",
            ready,
            into_cable: false,
        })
    }

    #[test]
    fn a_recorded_take_waits_for_the_monitor_then_plays() {
        let mut check = SoundCheck::default();
        let start = Instant::now();
        assert_eq!(
            check.step(&status(Phase::Recording, 1000), None, start),
            Step::Nothing
        );
        assert!(!check.wants_monitor(), "recording needs no monitor");
        let recorded = status(Phase::Recorded, 480_000);
        assert_eq!(check.step(&recorded, None, start), Step::Nothing);
        assert!(check.wants_monitor());
        assert_eq!(
            check.step(&recorded, headphones(false), start + Duration::from_secs(1)),
            Step::Nothing,
            "still opening"
        );
        assert_eq!(
            check.step(&recorded, headphones(true), start + Duration::from_secs(2)),
            Step::Play
        );
        let playing = status(Phase::Playing, 4_800);
        assert_eq!(check.step(&playing, headphones(true), start), Step::Nothing);
        assert!(check.wants_monitor());
        let state = check.state(&playing);
        assert_eq!(state.phase, "playing");
        assert_eq!(state.output.as_deref(), Some("Headphones"));
        assert!((state.seconds - 10.0).abs() < 1e-9);
        assert!((state.position - 0.1).abs() < 1e-9);
        assert!((state.peak_db.unwrap() + 6.02).abs() < 0.01);

        check.step(&status(Phase::Done, 480_000), headphones(true), start);
        assert!(!check.wants_monitor(), "the monitor it turned on goes off");
        assert_eq!(check.state(&status(Phase::Done, 480_000)).error, None);
    }

    #[test]
    fn it_never_plays_into_the_virtual_cable() {
        let mut check = SoundCheck::default();
        let cable = Some(MonitorView {
            name: "CABLE Input",
            ready: true,
            into_cable: true,
        });
        let step = check.step(&status(Phase::Recorded, 480_000), cable, Instant::now());
        assert!(matches!(step, Step::Stop(reason) if reason.contains("virtual cable")));
    }

    #[test]
    fn it_gives_up_without_a_monitor_or_when_audio_stalls() {
        let mut check = SoundCheck::default();
        let start = Instant::now();
        let recorded = status(Phase::Recorded, 480_000);
        assert_eq!(check.step(&recorded, None, start), Step::Nothing);
        let Step::Stop(reason) = check.step(&recorded, None, start + MONITOR_WAIT) else {
            panic!("waited long enough");
        };
        check.failed(reason);
        assert!(!check.wants_monitor());
        assert!(
            !check.is_live(&recorded),
            "until the audio side sees the stop"
        );
        assert_eq!(
            check.step(&recorded, None, start + MONITOR_WAIT),
            Step::Nothing
        );
        let stopped = check.state(&status(Phase::Stopped, 480_000));
        assert_eq!(stopped.phase, "stopped");
        assert!(stopped.error.unwrap().contains("monitor output"));

        check.started();
        let recording = status(Phase::Recording, 1000);
        assert_eq!(check.step(&recording, None, start), Step::Nothing);
        assert_eq!(
            check.step(&recording, None, start + Duration::from_secs(2)),
            Step::Nothing
        );
        assert!(matches!(
            check.step(&recording, None, start + STALL),
            Step::Stop(reason) if reason.contains("stopped hearing")
        ));
    }
}
