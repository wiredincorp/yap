//! Outputs of the user's mixes (roadmap F7). While the microphone path runs,
//! each output a mix names plays on its device in shared mode, fed from the
//! same capture thread as the monitor (`Passthrough::attach_mix_output`).
//! An output that fails is retried every [`RETRY_INTERVAL`]; its failure
//! never touches the main output or the monitor. Every output follows yap's
//! mute and output gain, so muting yap silences each cable an app may use as
//! a microphone.
//!
//! A cable carries one mix until yap's own driver (M6): the channels side
//! refuses a device for two mixes, and this side refuses yap's main output
//! and the monitor, so no mix is ever added into the stream or the
//! headphones by Windows.

use std::collections::HashMap;

use micchain_core::passthrough::{MixOutputInfo, Passthrough};
use tokio::time::Instant;

use super::lifecycle::RETRY_INTERVAL;
use super::{OUTPUT_LIMIT, UNANSWERED};
use crate::channels::{Channels, OutputReport, WantedOutput};
use crate::patience::Patience;

/// An output attached to the running path, as far as planning needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Attached {
    pub key: u64,
    pub slot: usize,
    pub device_id: String,
    pub failed: bool,
}

impl From<&MixOutputInfo> for Attached {
    fn from(info: &MixOutputInfo) -> Self {
        Self {
            key: info.id,
            slot: info.slot,
            device_id: info.stream.device_id.clone(),
            failed: info.failed,
        }
    }
}

/// What to do with the outputs this time.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Attached outputs to stop: no longer wanted, moved, or failed.
    pub detach: Vec<u64>,
    /// Outputs to open now.
    pub attach: Vec<WantedOutput>,
    /// Outputs that may not play, with why.
    pub refused: Vec<(u64, String)>,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Decides which outputs to stop and to open. `main` and `monitor` are the
/// devices yap's stream and monitor play on; `waiting` the outputs whose
/// retry is not due yet.
pub fn plan(
    wanted: &[WantedOutput],
    attached: &[Attached],
    main: &str,
    monitor: Option<&str>,
    waiting: &dyn Fn(u64) -> bool,
) -> Plan {
    let mut plan = Plan::default();
    let refused = |output: &WantedOutput| -> Option<String> {
        if same(&output.device_id, main) {
            Some(
                "This is yap's main output. Pick another cable: one cable carries one mix."
                    .to_owned(),
            )
        } else if monitor.is_some_and(|monitor| same(&output.device_id, monitor)) {
            Some(
                "This is your monitor. Pick another output: Windows would add the two together."
                    .to_owned(),
            )
        } else {
            None
        }
    };
    let mut kept = Vec::new();
    for output in attached {
        let still = wanted.iter().any(|w| {
            w.key == output.key && w.slot == output.slot && same(&w.device_id, &output.device_id)
        });
        if still && !output.failed {
            kept.push(output.key);
        } else {
            plan.detach.push(output.key);
        }
    }
    for output in wanted {
        if let Some(why) = refused(output) {
            if kept.contains(&output.key) {
                kept.retain(|&key| key != output.key);
                plan.detach.push(output.key);
            }
            plan.refused.push((output.key, why));
        } else if !kept.contains(&output.key) && !waiting(output.key) {
            plan.attach.push(output.clone());
        }
    }
    plan
}

/// The controller's side of the mix outputs: errors and when to retry.
#[derive(Default)]
pub struct MixOutputs {
    /// Outputs that failed to open or stopped, with why and when to retry.
    errors: HashMap<u64, (String, Instant)>,
    /// Outputs being opened, which a driver that hangs may never finish.
    opening: HashMap<u64, Patience>,
    /// What was last reported to the channels side.
    reported: Vec<OutputReport>,
}

impl MixOutputs {
    /// Brings the running path's mix outputs in line with the user's mixes
    /// and tells `channels` how each is doing. Clients poll the mixes while
    /// they show them, so nothing is published.
    pub async fn reconcile(&mut self, running: &mut Passthrough, channels: &Channels) {
        let now = Instant::now();
        // The channels side may be busy starting the second input; then
        // this waits for the next tick rather than holding up the controller.
        let Some(wanted) = channels.try_wanted_outputs() else {
            return;
        };
        if wanted.is_empty() && self.reported.is_empty() && running.mix_outputs().is_empty() {
            return;
        }
        let main = running.info().render.device_id.clone();
        let monitor = running.monitor_info().map(|info| info.device_id.clone());
        let attached: Vec<Attached> = running.mix_outputs().iter().map(Attached::from).collect();
        self.opening.retain(|_, opening| opening.busy());
        self.errors
            .retain(|key, _| wanted.iter().any(|output| output.key == *key));
        let plan = {
            let errors = &self.errors;
            plan(&wanted, &attached, &main, monitor.as_deref(), &|key| {
                errors.get(&key).is_some_and(|(_, retry)| *retry > now)
            })
        };
        for key in &plan.detach {
            if attached
                .iter()
                .any(|output| output.key == *key && output.failed)
            {
                self.errors.insert(
                    *key,
                    (
                        "It stopped playing; trying again.".to_owned(),
                        now + RETRY_INTERVAL,
                    ),
                );
            }
            running.detach_mix_output(*key);
        }
        for output in &plan.attach {
            let opening = self.opening.entry(output.key).or_default();
            let opened = if opening.busy() {
                Err(UNANSWERED.to_owned())
            } else {
                let (opener, device) = (running.output_opener(), output.device_id.clone());
                match opening.run(OUTPUT_LIMIT, move || opener.mix(&device)).await {
                    Ok(opened) => opened.map_err(|error| error.to_string()),
                    Err(_) => Err(UNANSWERED.to_owned()),
                }
            };
            let installed = opened.and_then(|opened| {
                running
                    .install_mix_output(output.key, output.slot, output.muted, opened)
                    .map_err(|error| error.to_string())
            });
            let now = Instant::now();
            match installed {
                Ok(()) => {
                    self.errors.remove(&output.key);
                }
                Err(error) => {
                    self.errors.insert(
                        output.key,
                        (format!("Unavailable: {error}"), now + RETRY_INTERVAL),
                    );
                }
            }
        }
        for (key, why) in &plan.refused {
            self.errors
                .insert(*key, (why.clone(), now + RETRY_INTERVAL));
        }
        let infos = running.mix_outputs();
        for output in &wanted {
            running.set_mix_output_muted(output.key, output.muted);
        }
        let reports: Vec<OutputReport> = wanted
            .iter()
            .map(|output| {
                let info = infos.iter().find(|info| info.id == output.key);
                let error = self.errors.get(&output.key).map(|(why, _)| why.clone());
                OutputReport {
                    mix_id: output.mix_id.clone(),
                    device_id: output.device_id.clone(),
                    running: info.is_some_and(|info| !info.failed),
                    error: if info.is_some() { None } else { error },
                    // Rounded, so a moving reading is not a change every tick.
                    latency_ms: info
                        .map(|info| info.latency_ms.round())
                        .filter(|&ms| ms > 0.0),
                    recording_id: info.and_then(|info| info.stream.cable_recording.clone()),
                }
            })
            .collect();
        self.report(channels, reports);
    }

    /// Audio stopped: no output plays, and nothing waits to be retried.
    pub fn stopped(&mut self, channels: &Channels) {
        self.errors.clear();
        self.report(channels, Vec::new());
    }

    fn report(&mut self, channels: &Channels, reports: Vec<OutputReport>) {
        if reports != self.reported && channels.try_report_outputs(&reports) {
            self.reported = reports;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(key: u64, slot: usize, device: &str) -> WantedOutput {
        WantedOutput {
            key,
            mix_id: format!("mix-{slot}"),
            slot,
            device_id: device.to_owned(),
            muted: false,
        }
    }

    fn attached(key: u64, slot: usize, device: &str, failed: bool) -> Attached {
        Attached {
            key,
            slot,
            device_id: device.to_owned(),
            failed,
        }
    }

    #[test]
    fn outputs_open_stay_and_close_with_the_mixes() {
        let none = |_| false;
        // Nothing attached yet: every output opens.
        let wants = [wanted(1, 0, "cable-a"), wanted(2, 1, "cable-b")];
        let step = plan(&wants, &[], "speakers", None, &none);
        assert_eq!(step.attach, wants);
        assert!(step.detach.is_empty() && step.refused.is_empty());

        // Running outputs stay; one no longer wanted stops; a failed one is
        // stopped and, once its retry is due, opened again.
        let running = [
            attached(1, 0, "CABLE-A", false),
            attached(2, 1, "cable-b", true),
            attached(3, 2, "cable-c", false),
        ];
        let step = plan(&wants, &running, "speakers", None, &none);
        assert_eq!(step.detach, [2, 3]);
        assert_eq!(step.attach, [wants[1].clone()]);

        // ...but not before its retry is due.
        let step = plan(&wants, &running, "speakers", None, &|key| key == 2);
        assert_eq!(step.detach, [2, 3]);
        assert!(step.attach.is_empty());

        // A mix that moved to another slot is reopened there.
        let moved = [attached(1, 3, "cable-a", false)];
        let step = plan(&wants[..1], &moved, "speakers", None, &none);
        assert_eq!(step.detach, [1]);
        assert_eq!(step.attach, [wants[0].clone()]);
    }

    #[test]
    fn a_mix_never_plays_into_the_stream_or_the_monitor() {
        let none = |_| false;
        let wants = [wanted(1, 0, "cable-a"), wanted(2, 1, "phones")];
        // The first is yap's main output, the second the monitor.
        let step = plan(&wants, &[], "CABLE-A", Some("phones"), &none);
        assert!(step.attach.is_empty());
        assert_eq!(
            step.refused.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(step.refused[0].1.contains("main output"));
        assert!(step.refused[1].1.contains("monitor"));

        // One that became the main output since it opened is stopped.
        let running = [attached(1, 0, "cable-a", false)];
        let step = plan(&wants[..1], &running, "cable-a", None, &none);
        assert_eq!(step.detach, [1]);
        assert!(step.attach.is_empty());
    }
}
