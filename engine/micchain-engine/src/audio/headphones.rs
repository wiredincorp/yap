//! The headphone path: what the user hears, through its own effect chain.
//!
//! Apps play to a source device (usually a virtual cable set as the Windows
//! default output). yap captures that device by loopback, runs the
//! headphone chain and plays the result on the headphones. The path is
//! independent of the microphone path: either runs without the other, and a
//! failure of one never stops the other.

use micchain_core::cable::CableDelay;
use micchain_core::chain::ChainConfig;
use micchain_core::devices::DataFlow;
use micchain_core::dsp::{InputChannels, db_to_gain};
use micchain_core::goxlr;
use micchain_core::passthrough::{AudioError, Passthrough, PassthroughConfig, PassthroughInfo};
use micchain_core::windows_output::{self, RenderRole};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::lifecycle::{RETRY_INTERVAL, Redirect};
use super::reconnect::{self, Resolution};
use super::{AudioStatus, CLOSE_LIMIT, Controller, OPEN_LIMIT, UNANSWERED};
use crate::meters::AnalysisMemory;
use crate::patience::Patience;
use crate::settings::{
    EngineOptions, HeadphoneSettings, HeadphoneSettingsPatch, MovedWindowsOutput, PatchEffect,
};
use crate::{info, warn};

/// What the headphone path is doing, for clients.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadphoneState {
    pub status: AudioStatus,
    /// Why the path is not running while it is enabled.
    pub error: Option<String>,
    /// How the source and the headphones were opened, while running.
    pub streams: Option<PassthroughInfo>,
}

/// The running headphone path and what is needed to keep it running.
pub(super) struct HeadphonePath {
    running: Option<Passthrough>,
    analysis: AnalysisMemory,
    error: Option<String>,
    pub(super) retry_at: Option<Instant>,
    /// Tags failures, so one from a path that was already replaced is ignored.
    generation: u64,
    /// The generation for which Windows' output was moved to the source.
    /// It is moved once per start, so a later change by the user stands.
    routed: Option<u64>,
    failures: mpsc::UnboundedSender<(u64, AudioError)>,
    opening: Patience,
    /// The devices last opened, to not try the same again while that hangs.
    opened: Option<(String, String)>,
}

impl HeadphonePath {
    pub(super) fn new(
        failures: mpsc::UnboundedSender<(u64, AudioError)>,
        analysis: AnalysisMemory,
    ) -> Self {
        Self {
            running: None,
            analysis,
            error: None,
            retry_at: None,
            generation: 0,
            routed: None,
            failures,
            opening: Patience::default(),
            opened: None,
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// While the path runs, the monitor plays to its source instead of the
    /// headphones, so it goes through the headphone chain.
    pub(super) fn monitor_redirect(&self) -> Option<Redirect<'_>> {
        self.running.as_ref().map(|running| Redirect {
            from: &running.info().render.device_id,
            to: &running.info().capture.device_id,
        })
    }

    /// How much later sound sent to `source` reaches the headphones, when that
    /// is where the path takes its sound from.
    pub(super) fn beyond_ms(&self, source: &str, chain: &ChainConfig) -> Option<f32> {
        let running = self.running.as_ref()?;
        let rate = running.info().sample_rate.max(1);
        let effects = chain.effect_latency_samples(rate) as f32 * 1000.0 / rate as f32;
        (running.info().capture.device_id == source).then(|| running.delay().path_ms + effects)
    }

    pub(super) fn publish_analysis(&mut self) {
        self.analysis
            .publish(self.running.as_mut().map(Passthrough::analyze));
    }

    pub(super) fn state(&self, settings: &HeadphoneSettings) -> HeadphoneState {
        HeadphoneState {
            status: match (&self.running, settings.enabled) {
                (Some(_), _) => AudioStatus::Running,
                (None, true) => AudioStatus::Recovering,
                (None, false) => AudioStatus::Stopped,
            },
            error: if settings.enabled {
                self.error.clone()
            } else {
                None
            },
            streams: self.running.as_ref().map(|running| running.info().clone()),
        }
    }

    /// Frees chain state the audio thread is done with.
    pub(super) fn tidy(&mut self) {
        if let Some(running) = &mut self.running {
            running.drop_retired();
        }
    }

    fn set_gain(&self, gain_db: f32) {
        if let Some(running) = &self.running {
            running.set_gain(db_to_gain(gain_db));
        }
    }

    async fn stop(&mut self) {
        self.analysis.publish(None);
        if let Some(running) = self.running.take() {
            // Dropping joins the stream threads, which can take a moment.
            let closing = Patience::default();
            let _ = closing.run(CLOSE_LIMIT, move || drop(running)).await;
            info!("headphones stopped");
        }
    }

    /// Hands a new chain to the running path, waiting out a crossfade.
    /// `false` when the audio thread is not taking updates.
    async fn push_chain(&mut self, chain: &ChainConfig) -> Result<bool, String> {
        let Some(running) = &mut self.running else {
            return Ok(true);
        };
        let update = chain.prepare(running.info().sample_rate)?.into();
        Ok(Controller::push_update(running, update).await)
    }
}

impl Controller {
    /// Stops the headphone path without changing its settings, on shutdown.
    /// Windows' output goes back to where it was, so nothing goes silent.
    pub(super) async fn headphones_off(&mut self) {
        self.headphones.stop().await;
        self.sync_windows_output().await;
    }

    /// Applies a change to the headphone settings.
    pub(super) async fn configure_headphones(
        &mut self,
        mut patch: HeadphoneSettingsPatch,
    ) -> Result<super::AudioState, String> {
        for id in [&mut patch.source_device_id, &mut patch.output_device_id] {
            if let Some(Some(old)) = id
                && let Some(new) = self.replaced_ids.get(old.as_str())
            {
                *old = new.clone();
            }
        }
        match self.settings.headphones.apply(patch)? {
            PatchEffect::Nothing => return Ok(self.state()),
            PatchEffect::Levels => {
                self.headphones.set_gain(self.settings.headphones.gain_db);
                self.sync_windows_output().await;
            }
            PatchEffect::Streams | PatchEffect::Monitoring => {
                self.headphones.error = None;
                self.headphones.retry_at = None;
                if !self.settings.headphones.enabled {
                    self.resolve_headphone_devices().await;
                }
                self.reconcile_headphones().await;
            }
        }
        self.save_settings();
        Ok(self.publish_and_return_state())
    }

    /// Replaces the headphone chain, live when the path runs.
    pub(super) async fn set_headphone_chain(
        &mut self,
        chain: ChainConfig,
    ) -> Result<super::AudioState, String> {
        HeadphoneSettings::check_chain(&chain)?;
        if !self.headphones.push_chain(&chain).await? {
            // The audio thread is not taking updates; reopen the path.
            self.headphones.stop().await;
            self.settings.headphones.chain = chain;
            self.reconcile_headphones().await;
        } else {
            self.settings.headphones.chain = chain;
        }
        self.save_settings();
        Ok(self.publish_and_return_state())
    }

    /// A stream of the headphone path died.
    pub(super) async fn headphones_failed(&mut self, generation: u64, error: AudioError) {
        if generation != self.headphones.generation || self.headphones.running.is_none() {
            return;
        }
        warn!("headphones stopped: {error}");
        self.headphones.stop().await;
        self.headphones.error = Some(error.to_string());
        // Usually a device was unplugged; its device change retries sooner.
        self.headphones.retry_at = Some(Instant::now() + RETRY_INTERVAL);
        self.sync_windows_output().await;
        self.reconcile_monitor().await;
        self.publish_state();
    }

    /// Makes the headphone path match its settings, then Windows' output and
    /// the monitor match the path.
    pub(super) async fn reconcile_headphones(&mut self) {
        self.reconcile_headphone_path().await;
        self.sync_windows_output().await;
        // The monitor goes through the headphone chain while it runs.
        self.reconcile_monitor().await;
    }

    async fn reconcile_headphone_path(&mut self) {
        self.headphones.retry_at = None;
        if !self.settings.headphones.enabled {
            self.headphones.stop().await;
            self.headphones.error = None;
            return;
        }
        // A microphone that follows the Windows default output is not in the
        // way: with Windows routed to the source it is heard through the
        // headphone chain, like the monitor.
        let microphone_output = self
            .running
            .as_ref()
            .filter(|_| self.settings.render_device_id.is_some())
            .map(|running| running.info().render.device_id.clone());
        let mut problem = self
            .settings
            .headphones
            .device_problem(microphone_output.as_deref());
        if problem.is_none() {
            // A device that is missing comes back with a device change,
            // which tries again. A device found under a new ID is checked
            // once more.
            problem = self.resolve_headphone_devices().await.or_else(|| {
                self.settings
                    .headphones
                    .device_problem(microphone_output.as_deref())
            });
        }
        if let Some(problem) = problem {
            self.headphones.stop().await;
            self.headphones.error = Some(problem);
            return;
        }
        let settings = &self.settings.headphones;
        let (Some(source), Some(output)) = (
            settings.source_device_id.clone(),
            settings.output_device_id.clone(),
        ) else {
            return;
        };
        if let Some(running) = &self.headphones.running {
            let info = running.info();
            if !running.has_failed()
                && info.capture.device_id == source
                && info.render.device_id == output
            {
                return;
            }
            self.headphones.stop().await;
        }

        let devices = Some((source.clone(), output.clone()));
        if self.headphones.opening.busy() && self.headphones.opened == devices {
            self.headphones.error = Some(UNANSWERED.to_owned());
            self.headphones.retry_at = Some(Instant::now() + RETRY_INTERVAL);
            return;
        }
        self.headphones.opened = devices;
        let options = EngineOptions::AUTO;
        let config = PassthroughConfig {
            chain: settings.chain.clone(),
            capture_device: Some(source),
            render_device: Some(output),
            loopback: true,
            // Music and games stay stereo; only the microphone is centred.
            input_channels: InputChannels::Stereo,
            low_latency: options.low_latency,
            exclusive_capture: false,
            exclusive_render: false,
            asio: false,
            asio_driver: None,
            asio_long_buffer: false,
            direct_monitor: None,
            asio_buffer: Default::default(),
            margin_ms: Some(options.margin_ms),
            cable_delay: CableDelay::Estimate,
            gain: db_to_gain(settings.gain_db),
            muted: false,
        };
        self.headphones.generation += 1;
        let generation = self.headphones.generation;
        let failures = self.headphones.failures.clone();
        let opening = self.headphones.opening.clone();
        let started = opening
            .run(OPEN_LIMIT, move || {
                Passthrough::start(config, move |error| {
                    let _ = failures.send((generation, error));
                })
            })
            .await
            .unwrap_or_else(|_| Err(AudioError::new(UNANSWERED)));
        match started {
            Ok(running) => {
                let streams = running.info();
                info!(
                    "headphones running: '{}' -> '{}' at {} Hz",
                    streams.capture.device_name, streams.render.device_name, streams.sample_rate,
                );
                self.headphones.running = Some(running);
                self.headphones.error = None;
            }
            Err(error) => {
                let message = error.to_string();
                if self.headphones.error.as_deref() != Some(message.as_str()) {
                    warn!("headphones could not start: {message}");
                }
                self.headphones.error = Some(message);
                self.headphones.retry_at = Some(Instant::now() + RETRY_INTERVAL);
            }
        }
    }

    /// Finds the saved source and headphones in the device list, by ID or,
    /// when Windows gave the device a new ID, by name. A device that is not
    /// there is not replaced by a default: the path waits for it, and this
    /// says which one it is.
    async fn resolve_headphone_devices(&mut self) -> Option<String> {
        self.refresh_defaults().await;
        // Without a listing, try the saved IDs as they are.
        let devices = self.devices_seen.as_ref()?;
        let headphones = &mut self.settings.headphones;
        let mut changed = false;
        let mut missing = None;
        for (role, id, name) in [
            (
                "The source device",
                &mut headphones.source_device_id,
                &mut headphones.source_device_name,
            ),
            (
                "Your headphones",
                &mut headphones.output_device_id,
                &mut headphones.output_device_name,
            ),
        ] {
            let Some(saved) = id.clone() else { continue };
            match reconnect::resolve(devices, DataFlow::Render, &saved, name.as_deref()) {
                Resolution::Exact { name: seen } => {
                    if name.as_deref() != Some(seen.as_str()) {
                        *name = Some(seen);
                        changed = true;
                    }
                }
                Resolution::Renamed {
                    id: new,
                    name: seen,
                } => {
                    info!("'{seen}' is back under a new endpoint ID; using it again (headphones)");
                    self.replaced_ids.insert(saved, new.clone());
                    *id = Some(new);
                    *name = Some(seen);
                    changed = true;
                }
                Resolution::Ambiguous { .. } | Resolution::Missing => {
                    missing.get_or_insert_with(|| match name.as_deref() {
                        Some(name) => format!("'{name}' is not connected"),
                        None => format!("{role} is not connected"),
                    });
                }
            }
        }
        if changed {
            self.save_settings();
        }
        missing
    }

    /// Keeps Windows' default output on the source exactly while the path
    /// runs and the user asked for that, and puts it back otherwise. Every
    /// role still on the source goes back to where it was, or to the
    /// headphones, so turning the path off (or quitting) never leaves
    /// Windows playing into a cable nobody hears.
    pub(super) async fn sync_windows_output(&mut self) {
        let settings = &self.settings.headphones;
        let source = self
            .headphones
            .running
            .as_ref()
            .filter(|_| settings.route_windows_output)
            .map(|running| running.info().capture.device_id.clone());
        let moved = match source {
            Some(source) => {
                if self.headphones.routed == Some(self.headphones.generation) {
                    return;
                }
                self.headphones.routed = Some(self.headphones.generation);
                let previous = settings.windows_output_moved.clone();
                match tokio::task::spawn_blocking(move || move_windows_output(&source, previous))
                    .await
                {
                    Ok(Ok(moved)) => {
                        info!("Windows output moved to the headphone source");
                        Some(moved)
                    }
                    Ok(Err(error)) => {
                        warn!("could not move the Windows output to the headphone source: {error}");
                        settings.windows_output_moved.clone()
                    }
                    Err(_) => settings.windows_output_moved.clone(),
                }
            }
            None => {
                self.headphones.routed = None;
                let Some(moved) = settings.windows_output_moved.clone() else {
                    return;
                };
                let fallback = settings.output_device_id.clone();
                match tokio::task::spawn_blocking(move || {
                    restore_windows_output(&moved, fallback.as_deref())
                })
                .await
                {
                    Ok(Ok(())) => info!("Windows output put back"),
                    Ok(Err(error)) => warn!("could not put the Windows output back: {error}"),
                    Err(_) => {}
                }
                None
            }
        };
        if self.settings.headphones.windows_output_moved != moved {
            self.settings.headphones.windows_output_moved = moved;
            self.save_settings();
        }
    }
}

/// Makes `source` the default for both playback roles, remembering where each
/// role played before. A role already on `previous`'s source keeps the record
/// made when it was first moved. Calls that have a GoXLR channel of their own
/// stay on it: moved, they would come out of its System channel, where their
/// fader does nothing.
fn move_windows_output(
    source: &str,
    previous: Option<MovedWindowsOutput>,
) -> Result<MovedWindowsOutput, String> {
    let current = windows_output::render_defaults()?;
    let previous = previous.unwrap_or_default();
    let from =
        |now: &Option<String>, before| moved_from(source, &previous.source, now.as_deref(), before);
    let mut moved = MovedWindowsOutput {
        source: source.to_owned(),
        everything: from(&current.everything, previous.everything.clone()),
        communications: from(&current.communications, previous.communications.clone()),
    };
    let name = |id: &Option<String>| id.as_deref().and_then(windows_output::device_name);
    let apart = goxlr::calls_apart(
        name(&moved.everything).as_deref(),
        name(&moved.communications).as_deref(),
    );
    // Where calls go: back to their channel, if an older yap moved them.
    let calls = if apart {
        moved.communications.take()
    } else {
        Some(source.to_owned())
    };
    for (role, now, to) in [
        (
            RenderRole::Everything,
            current.everything,
            Some(source.to_owned()),
        ),
        (RenderRole::Communications, current.communications, calls),
    ] {
        if let Some(to) = to.filter(|to| now.as_ref() != Some(to)) {
            windows_output::set_render_default(&to, role)?;
        }
    }
    Ok(moved)
}

/// Where a role should go back to once `source` is no longer the output:
/// the earlier record when the role is already on a source yap moved it to,
/// else the device it plays to now.
fn moved_from(
    source: &str,
    previous_source: &str,
    now: Option<&str>,
    before: Option<String>,
) -> Option<String> {
    match now {
        Some(id) if id == source || (!previous_source.is_empty() && id == previous_source) => {
            before
        }
        other => other.map(str::to_owned),
    }
}

/// Puts each role that still plays to the source back where it was, or on the
/// headphones when that is unknown or gone. A role the user changed since is
/// left alone.
fn restore_windows_output(
    moved: &MovedWindowsOutput,
    headphones: Option<&str>,
) -> Result<(), String> {
    let current = windows_output::render_defaults()?;
    let mut problem = None;
    for (role, now, before) in [
        (
            RenderRole::Everything,
            current.everything,
            moved.everything.as_deref(),
        ),
        (
            RenderRole::Communications,
            current.communications,
            moved.communications.as_deref(),
        ),
    ] {
        if now.as_deref() != Some(moved.source.as_str()) {
            continue;
        }
        let targets = [before, headphones];
        let mut targets = targets
            .into_iter()
            .flatten()
            .filter(|id| *id != moved.source);
        let restored = targets.any(|id| windows_output::set_render_default(id, role).is_ok());
        if !restored {
            problem.get_or_insert_with(|| "no other playback device took the output".to_owned());
        }
    }
    problem.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::moved_from;

    #[test]
    fn a_moved_output_remembers_where_it_was_first() {
        // Headphones were the default: they are where it goes back to.
        assert_eq!(
            moved_from("cable", "", Some("phones"), None),
            Some("phones".to_owned())
        );
        // Already on the source (the user set it, or yap did): keep the record.
        assert_eq!(
            moved_from("cable", "cable", Some("cable"), Some("phones".to_owned())),
            Some("phones".to_owned())
        );
        assert_eq!(moved_from("cable", "", Some("cable"), None), None);
        // The source changed while running: the first record still stands.
        assert_eq!(
            moved_from(
                "cable-b",
                "cable-a",
                Some("cable-a"),
                Some("phones".to_owned())
            ),
            Some("phones".to_owned())
        );
        assert_eq!(moved_from("cable", "", None, None), None);
    }
}
