//! What the exclusive-mode trials found, so a device is not tried again every
//! time audio starts.
//!
//! A trial plays half a second of silence for each period, and the microphone
//! is silent meanwhile. On the Steam cable that was a second of every start,
//! stop-and-start and device change. The answer depends only on the device,
//! its format and the period, so it is kept, also across restarts of the
//! engine (which saves [`remembered`] and gives it back with [`remember`]).

use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A shorter period can pass a trial by luck, so it has to pass this often
/// before it is trusted; the longest one is safe after one pass.
const PASSES: u8 = 3;
/// Once can be a busy moment.
const FAILS: u8 = 2;
/// After this the device is tried again: its driver may have changed.
const KEPT_SECS: u64 = 30 * 24 * 3600;

/// What the trials of one period on one device found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trial {
    pub device: String,
    /// The rate and sample layout it was tried with.
    pub format: String,
    pub period_100ns: i64,
    pub passes: u8,
    pub fails: u8,
    /// Unix time of the last trial, in seconds.
    pub at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Keeps,
    DoesNot,
    Unknown,
}

static TRIALS: Mutex<Vec<Trial>> = Mutex::new(Vec::new());

/// Every trial still worth remembering.
pub fn remembered() -> Vec<Trial> {
    TRIALS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Gives back what an earlier engine found.
pub fn remember(trials: Vec<Trial>) {
    let now = now();
    *TRIALS.lock().unwrap_or_else(PoisonError::into_inner) = trials
        .into_iter()
        .filter(|trial| trial.at <= now && now - trial.at < KEPT_SECS)
        .collect();
}

pub(super) fn verdict(device: &str, format: &str, period: i64, longest: bool) -> Verdict {
    let trials = TRIALS.lock().unwrap_or_else(PoisonError::into_inner);
    trials
        .iter()
        .find(|trial| trial.is(device, format, period))
        .map_or(Verdict::Unknown, |trial| trial.verdict(longest))
}

pub(super) fn record(device: &str, format: &str, period: i64, passed: bool) {
    let mut trials = TRIALS.lock().unwrap_or_else(PoisonError::into_inner);
    let index = trials
        .iter()
        .position(|trial| trial.is(device, format, period))
        .unwrap_or_else(|| {
            trials.push(Trial {
                device: device.to_owned(),
                format: format.to_owned(),
                period_100ns: period,
                passes: 0,
                fails: 0,
                at: 0,
            });
            trials.len() - 1
        });
    let trial = &mut trials[index];
    trial.at = now();
    if passed {
        trial.passes = trial.passes.saturating_add(1);
    } else {
        trial.fails = trial.fails.saturating_add(1);
    }
}

/// The device did not do what was remembered, so it is tried afresh next time.
pub(super) fn forget(device: &str) {
    TRIALS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|trial| !trial.device.eq_ignore_ascii_case(device));
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

impl Trial {
    fn is(&self, device: &str, format: &str, period: i64) -> bool {
        self.period_100ns == period
            && self.format == format
            && self.device.eq_ignore_ascii_case(device)
    }

    fn verdict(&self, longest: bool) -> Verdict {
        if longest {
            // A failure is not held against the last resort: without it the
            // stream would stay shared until the memory expires.
            return match (self.passes, self.fails) {
                (1.., 0) => Verdict::Keeps,
                _ => Verdict::Unknown,
            };
        }
        match (self.passes, self.fails) {
            (_, FAILS..) => Verdict::DoesNot,
            (PASSES.., 0) => Verdict::Keeps,
            _ => Verdict::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_period_is_trusted_only_when_the_trials_agree() {
        let device = "{trial-agree}";
        let ask = |longest| verdict(device, "48000", 50_000, longest);
        assert_eq!(ask(false), Verdict::Unknown);
        // One lucky pass is not enough for a short period.
        record(device, "48000", 50_000, true);
        assert_eq!(ask(false), Verdict::Unknown);
        assert_eq!(ask(true), Verdict::Keeps);
        record(device, "48000", 50_000, false);
        assert_eq!(ask(false), Verdict::Unknown);
        assert_eq!(ask(true), Verdict::Unknown);
        record(device, "48000", 50_000, false);
        assert_eq!(ask(false), Verdict::DoesNot);
        // Another format or period is another question.
        assert_eq!(verdict(device, "96000", 50_000, false), Verdict::Unknown);
        assert_eq!(verdict(device, "48000", 100_000, true), Verdict::Unknown);
        forget("{TRIAL-AGREE}");
        assert_eq!(ask(false), Verdict::Unknown);
    }

    #[test]
    fn old_answers_expire() {
        let trial = |at| Trial {
            device: "{trial-old}".into(),
            format: "48000".into(),
            period_100ns: 100_000,
            passes: 1,
            fails: 0,
            at,
        };
        let kept = |trial: &Trial| trial.at <= now() && now() - trial.at < KEPT_SECS;
        assert!(kept(&trial(now())));
        assert!(!kept(&trial(now() - KEPT_SECS - 1)));
        assert!(!kept(&trial(now() + 1000)));
    }
}
