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
use micchain_core::passthrough::{AudioError, Passthrough, PassthroughConfig, PassthroughInfo};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::lifecycle::RETRY_INTERVAL;
use super::reconnect::{self, Resolution};
use super::{AudioStatus, Controller};
use crate::meters::AnalysisMemory;
use crate::settings::{EngineOptions, HeadphoneSettings, HeadphoneSettingsPatch, PatchEffect};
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
    failures: mpsc::UnboundedSender<(u64, AudioError)>,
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
            failures,
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.running.is_some()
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
            let _ = tokio::task::spawn_blocking(move || drop(running)).await;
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
    pub(super) async fn headphones_off(&mut self) {
        self.headphones.stop().await;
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
        self.publish_state();
    }

    /// Makes the headphone path match its settings.
    pub(super) async fn reconcile_headphones(&mut self) {
        self.headphones.retry_at = None;
        if !self.settings.headphones.enabled {
            self.headphones.stop().await;
            self.headphones.error = None;
            return;
        }
        let microphone_output = self
            .running
            .as_ref()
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
            margin_ms: Some(options.margin_ms),
            cable_delay: CableDelay::Estimate,
            gain: db_to_gain(settings.gain_db),
            muted: false,
        };
        self.headphones.generation += 1;
        let generation = self.headphones.generation;
        let failures = self.headphones.failures.clone();
        let started = tokio::task::spawn_blocking(move || {
            Passthrough::start(config, move |error| {
                let _ = failures.send((generation, error));
            })
        })
        .await
        .expect("starting the headphones does not panic");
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
}
