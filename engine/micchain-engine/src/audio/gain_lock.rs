//! Keeps the gain lock (`micchain_core::gain_lock`) on the input the
//! microphone path uses, and turns what it reports into state and settings.
//!
//! Control-plane only: the lock runs on its own thread and talks to Windows'
//! endpoint volume, never to an audio stream.

use micchain_core::gain_lock::{GainLock, LockEvent};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::settings::{AudioSettings, HeldLevel};

/// What the lock is doing, for clients.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GainLockState {
    /// The input endpoint the lock watches, or `None` when it is off.
    pub device_id: Option<String>,
    /// The Windows level it holds, 0 to 1, once known.
    pub level: Option<f32>,
    /// How often it has put the level back since it started on this input.
    pub restores: u32,
    /// The level another app had set the last time the lock put it back.
    pub last_restored_from: Option<f32>,
    /// Why the level cannot be held, when it cannot.
    pub error: Option<String>,
}

/// The input to hold and the level to hold on it (`None`: the one it has
/// when the lock starts), or `None` when the lock should not run. The lock
/// runs while it is on and the microphone path is meant to run; `endpoint`
/// is the Windows input that path uses, when known.
pub fn wanted(settings: &AudioSettings, endpoint: Option<&str>) -> Option<(String, Option<f32>)> {
    if !settings.gain_lock || !settings.enabled {
        return None;
    }
    let endpoint = endpoint.filter(|id| !id.is_empty())?;
    Some((
        endpoint.to_owned(),
        HeldLevel::for_device(settings.gain_lock_level.as_ref(), endpoint),
    ))
}

/// What to do with the running lock.
#[derive(Debug, PartialEq)]
pub enum Plan {
    Keep,
    Stop,
    /// Stop any running lock and hold `target` on `device_id`.
    Start {
        device_id: String,
        target: Option<f32>,
    },
}

/// What an event from the lock asks of the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventEffect {
    /// A lock that has since been replaced, or nothing a client shows.
    Ignore,
    /// Publish the state.
    Publish,
    /// The level was put back; publish soon, so an app that keeps fighting
    /// does not cause a state event for every restore.
    PublishSoon,
    /// The lock took the input's level as the one to hold: save it, then
    /// publish.
    SaveAndPublish,
}

struct Current {
    device_id: String,
    target: Option<f32>,
    generation: u64,
}

pub struct GainLockKeeper {
    current: Option<Current>,
    lock: Option<GainLock>,
    generation: u64,
    events: mpsc::UnboundedSender<(u64, LockEvent)>,
    state: GainLockState,
}

impl GainLockKeeper {
    pub fn new(events: mpsc::UnboundedSender<(u64, LockEvent)>) -> Self {
        Self {
            current: None,
            lock: None,
            generation: 0,
            events,
            state: GainLockState::default(),
        }
    }

    pub fn state(&self) -> &GainLockState {
        &self.state
    }

    /// What it takes to get from the running lock to `wanted`. A lock that
    /// last reported a failure is started again, so a device change or a
    /// settings change retries it.
    pub fn plan(&self, wanted: Option<(String, Option<f32>)>) -> Plan {
        match (wanted, &self.current) {
            (None, None) => Plan::Keep,
            (None, Some(_)) => Plan::Stop,
            (Some((device_id, target)), Some(current))
                if current.device_id == device_id
                    && current.target == target
                    && self.state.error.is_none() =>
            {
                Plan::Keep
            }
            (Some((device_id, target)), _) => Plan::Start { device_id, target },
        }
    }

    /// Forgets the running lock and hands it back, so the caller can drop it
    /// off the controller task: dropping joins its thread.
    pub fn stop(&mut self) -> Option<GainLock> {
        self.current = None;
        self.state = GainLockState::default();
        self.lock.take()
    }

    /// Starts holding `target` on `device_id`. A lock must not be running.
    pub fn start(&mut self, device_id: String, target: Option<f32>) {
        let generation = self.begin(device_id.clone(), target);
        let events = self.events.clone();
        match GainLock::start(device_id, target, move |event| {
            let _ = events.send((generation, event));
        }) {
            Ok(lock) => self.lock = Some(lock),
            Err(error) => self.state.error = Some(error),
        }
    }

    /// Records a lock starting, without starting one; `start` and the tests
    /// share it.
    fn begin(&mut self, device_id: String, target: Option<f32>) -> u64 {
        self.generation += 1;
        self.state = GainLockState {
            device_id: Some(device_id.clone()),
            level: target,
            ..GainLockState::default()
        };
        self.current = Some(Current {
            device_id,
            target,
            generation: self.generation,
        });
        self.generation
    }

    /// Takes an event from lock `generation` into the state, and into
    /// `settings` when the lock adopted the input's level.
    pub fn event(
        &mut self,
        generation: u64,
        event: LockEvent,
        settings: &mut AudioSettings,
    ) -> EventEffect {
        let Some(current) = self
            .current
            .as_mut()
            .filter(|current| current.generation == generation)
        else {
            return EventEffect::Ignore;
        };
        match event {
            LockEvent::Holding { level, adopted } => {
                self.state.level = Some(level);
                self.state.error = None;
                if adopted {
                    // Held from now on, also after a restart of the engine.
                    current.target = Some(level);
                    settings.gain_lock_level = Some(HeldLevel {
                        device_id: current.device_id.clone(),
                        level,
                    });
                    EventEffect::SaveAndPublish
                } else {
                    EventEffect::Publish
                }
            }
            LockEvent::Restored { from, .. } => {
                self.state.restores = self.state.restores.saturating_add(1);
                self.state.last_restored_from = Some(from);
                self.state.error = None;
                EventEffect::PublishSoon
            }
            LockEvent::Failed(error) => {
                self.state.error = Some(error);
                EventEffect::Publish
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked(enabled: bool) -> AudioSettings {
        AudioSettings {
            enabled,
            gain_lock: true,
            ..AudioSettings::default()
        }
    }

    fn keeper() -> GainLockKeeper {
        GainLockKeeper::new(mpsc::unbounded_channel().0)
    }

    #[test]
    fn the_lock_runs_only_while_it_is_on_and_the_microphone_is() {
        assert_eq!(wanted(&AudioSettings::default(), Some("{mic}")), None);
        assert_eq!(wanted(&locked(false), Some("{mic}")), None);
        assert_eq!(wanted(&locked(true), None), None);
        assert_eq!(wanted(&locked(true), Some("")), None);
        assert_eq!(
            wanted(&locked(true), Some("{mic}")),
            Some(("{mic}".to_owned(), None))
        );
    }

    #[test]
    fn a_held_level_is_used_only_on_its_own_input() {
        let settings = AudioSettings {
            gain_lock_level: Some(HeldLevel {
                device_id: "{mic}".into(),
                level: 0.8,
            }),
            ..locked(true)
        };
        assert_eq!(
            wanted(&settings, Some("{mic}")),
            Some(("{mic}".to_owned(), Some(0.8)))
        );
        assert_eq!(
            wanted(&settings, Some("{usb}")),
            Some(("{usb}".to_owned(), None)),
            "another microphone's level is its own"
        );
    }

    #[test]
    fn adopting_the_input_level_saves_it_and_does_not_restart_the_lock() {
        let mut keeper = keeper();
        let mut settings = locked(true);
        let want = wanted(&settings, Some("{mic}"));
        assert_eq!(
            keeper.plan(want.clone()),
            Plan::Start {
                device_id: "{mic}".into(),
                target: None
            }
        );
        let generation = keeper.begin("{mic}".into(), None);
        let effect = keeper.event(
            generation,
            LockEvent::Holding {
                level: 0.64,
                adopted: true,
            },
            &mut settings,
        );
        assert_eq!(effect, EventEffect::SaveAndPublish);
        assert_eq!(
            settings.gain_lock_level,
            Some(HeldLevel {
                device_id: "{mic}".into(),
                level: 0.64
            })
        );
        assert_eq!(keeper.state().level, Some(0.64));
        assert_eq!(keeper.plan(wanted(&settings, Some("{mic}"))), Plan::Keep);
    }

    #[test]
    fn restores_are_counted_and_published_soon() {
        let mut keeper = keeper();
        let mut settings = locked(true);
        let generation = keeper.begin("{mic}".into(), Some(0.5));
        for from in [0.3, 0.2] {
            let effect = keeper.event(
                generation,
                LockEvent::Restored { from, to: 0.5 },
                &mut settings,
            );
            assert_eq!(effect, EventEffect::PublishSoon);
        }
        assert_eq!(keeper.state().restores, 2);
        assert_eq!(keeper.state().last_restored_from, Some(0.2));
        assert_eq!(settings.gain_lock_level, None, "a restore saves nothing");
    }

    #[test]
    fn events_from_a_replaced_lock_are_ignored() {
        let mut keeper = keeper();
        let mut settings = locked(true);
        let old = keeper.begin("{mic}".into(), None);
        keeper.stop();
        keeper.begin("{usb}".into(), None);
        let effect = keeper.event(
            old,
            LockEvent::Holding {
                level: 0.9,
                adopted: true,
            },
            &mut settings,
        );
        assert_eq!(effect, EventEffect::Ignore);
        assert_eq!(settings.gain_lock_level, None);
        assert_eq!(keeper.state().device_id.as_deref(), Some("{usb}"));
    }

    #[test]
    fn a_new_input_or_turning_it_off_changes_the_plan() {
        let mut keeper = keeper();
        keeper.begin("{mic}".into(), Some(0.5));
        assert_eq!(keeper.plan(None), Plan::Stop);
        assert_eq!(
            keeper.plan(Some(("{usb}".into(), None))),
            Plan::Start {
                device_id: "{usb}".into(),
                target: None
            }
        );
        assert!(keeper.stop().is_none(), "no real lock in these tests");
        assert_eq!(keeper.state(), &GainLockState::default());
        assert_eq!(keeper.plan(None), Plan::Keep);
    }

    #[test]
    fn a_failure_is_shown_until_the_lock_holds_again() {
        let mut keeper = keeper();
        let mut settings = locked(true);
        let generation = keeper.begin("{mic}".into(), Some(0.5));
        keeper.event(
            generation,
            LockEvent::Failed("could not set the input's level".into()),
            &mut settings,
        );
        assert!(keeper.state().error.is_some());
        assert_eq!(
            keeper.plan(Some(("{mic}".into(), Some(0.5)))),
            Plan::Start {
                device_id: "{mic}".into(),
                target: Some(0.5)
            },
            "the next reconcile tries again"
        );
        keeper.event(
            generation,
            LockEvent::Restored { from: 0.1, to: 0.5 },
            &mut settings,
        );
        assert_eq!(keeper.state().error, None);
    }
}
