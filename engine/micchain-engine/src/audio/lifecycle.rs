use std::time::Duration;
use tokio::time::Instant;

use super::AudioSettings;

pub(super) const RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// What stopped audio is often over in a moment, such as an ASIO driver that
/// changed its settings and asks for a restart: the first tries come quickly.
/// After these it is every [`RETRY_INTERVAL`].
pub(super) const FIRST_RETRIES: [Duration; 3] = [
    Duration::from_millis(100),
    Duration::from_millis(400),
    Duration::from_secs(1),
];
/// While a chosen device is not connected. Its return raises a device change,
/// which starts audio at once; this covers a change Windows did not report.
pub(super) const WAITING_INTERVAL: Duration = Duration::from_secs(10);
/// A device that stops responding this many times in a row, each time soon
/// after it started, is stuck: its driver is wedged, and only unplugging it
/// or switching it off and on brings it back. Any driver can get there.
pub(super) const STUCK_AFTER: u32 = 3;
/// How long a run must last before its device counts as working again.
pub(super) const STUCK_WINDOW: Duration = Duration::from_secs(20);
/// Retrying a stuck device every few seconds only churns its driver; a
/// replug raises a device change, which retries at once.
pub(super) const STUCK_RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// The device a stall error is about: ("input", capture) or ("output", render).
pub(super) fn stalled_device<'a>(
    error: &str,
    capture: &'a str,
    render: &'a str,
) -> Option<(&'static str, &'a str)> {
    match error {
        "the input device stopped responding" => Some(("input", capture)),
        "the output device stopped responding" => Some(("output", render)),
        _ => None,
    }
}

/// A successful observation can report that Windows has no default. A
/// missing observation means the query failed or has yet to run.
pub(super) struct DefaultEndpoints {
    pub capture: Option<String>,
    pub render: Option<String>,
}

pub(super) struct MainStreams<'a> {
    pub capture: &'a str,
    pub render: &'a str,
    pub failed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MainAction {
    Stop,
    Keep,
    Start,
    Restart,
}

pub(super) fn main_action(
    settings: &AudioSettings,
    defaults: Option<&DefaultEndpoints>,
    streams: Option<MainStreams<'_>>,
) -> MainAction {
    if !settings.enabled {
        return MainAction::Stop;
    }
    let Some(streams) = streams else {
        return MainAction::Start;
    };
    if streams.failed
        || !endpoint_matches(
            settings.capture_device_id.as_deref(),
            defaults.map(|ids| ids.capture.as_deref()),
            streams.capture,
        )
        || !endpoint_matches(
            settings.render_device_id.as_deref(),
            defaults.map(|ids| ids.render.as_deref()),
            streams.render,
        )
    {
        return MainAction::Restart;
    }
    MainAction::Keep
}

fn endpoint_matches(selected: Option<&str>, default: Option<Option<&str>>, actual: &str) -> bool {
    match (selected, default) {
        (Some(id), _) => id == actual,
        (None, Some(id)) => id == Some(actual),
        (None, None) => true,
    }
}

/// Plays what would go to `from` on `to` instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Redirect<'a> {
    pub from: &'a str,
    pub to: &'a str,
}

pub(super) struct MonitorStream<'a> {
    pub endpoint: &'a str,
    pub failed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MonitorAction<'a> {
    Stop,
    Keep,
    Wait,
    Attach(Option<&'a str>),
}

#[derive(Default)]
pub(super) struct Lifecycle {
    generation: u64,
    active_generation: Option<u64>,
    pub error: Option<String>,
    pub retry_at: Option<Instant>,
    /// The requested selection for the attached monitor, including default.
    monitor_selection: Option<Option<String>>,
    pub monitor_error: Option<String>,
    monitor_retry_at: Option<Instant>,
    started_at: Option<Instant>,
    /// Failures since audio last ran for [`STUCK_WINDOW`].
    failures: usize,
    /// Stalls in a row, each within [`STUCK_WINDOW`] of starting.
    stalls: u32,
    /// The error names a stuck device, and stays until a run proves it works.
    stuck: bool,
    /// A sound check needs a monitor to play on, so one runs even while the
    /// user has monitoring off.
    monitor_forced: bool,
}

impl Lifecycle {
    pub fn begin_start(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub fn started(&mut self, generation: u64, now: Instant) {
        self.active_generation = Some(generation);
        self.started_at = Some(now);
        self.retry_at = None;
        if !self.stuck {
            self.error = None;
        }
    }

    pub fn accepts_failure(&self, generation: u64) -> bool {
        self.active_generation == Some(generation)
    }

    /// `stalled` is the direction and name of the device that stopped
    /// responding, when that is why audio stopped (see [`stalled_device`]).
    pub fn failed(&mut self, error: String, stalled: Option<(&str, &str)>, now: Instant) {
        let soon = self
            .started_at
            .take()
            .is_some_and(|started| now.duration_since(started) < STUCK_WINDOW);
        self.active_generation = None;
        self.stalls = match stalled {
            Some(_) if soon => self.stalls + 1,
            Some(_) => 1,
            None => 0,
        };
        self.stuck = self.stalls >= STUCK_AFTER;
        match stalled {
            Some((what, device)) if self.stuck => {
                self.error = Some(format!(
                    "the {what} device '{device}' keeps stopping; unplug it and plug it back in, or switch it off and on"
                ));
                self.retry_at = Some(now + STUCK_RETRY_INTERVAL);
            }
            _ => {
                self.error = Some(error);
                let wait = match stalled {
                    // A stalled driver gets time to settle.
                    Some(_) => RETRY_INTERVAL,
                    None => FIRST_RETRIES
                        .get(self.failures)
                        .copied()
                        .unwrap_or(RETRY_INTERVAL),
                };
                self.retry_at = Some(now + wait);
            }
        }
        self.failures += 1;
    }

    /// Audio cannot start until a chosen device is back; `reason` says which.
    pub fn waiting(&mut self, reason: String, now: Instant) {
        self.active_generation = None;
        self.started_at = None;
        self.error = Some(reason);
        self.retry_at = Some(now + WAITING_INTERVAL);
        // It is a fresh start once the device is there.
        self.failures = 0;
        self.stalls = 0;
        self.stuck = false;
    }

    /// Called while audio runs. Once a run outlasts [`STUCK_WINDOW`], its
    /// device works again: returns true when that clears a stuck error.
    pub fn healthy(&mut self, now: Instant) -> bool {
        if self
            .started_at
            .is_none_or(|started| now.duration_since(started) < STUCK_WINDOW)
        {
            return false;
        }
        self.stalls = 0;
        self.failures = 0;
        if !std::mem::take(&mut self.stuck) {
            return false;
        }
        self.error = None;
        true
    }

    pub fn is_stuck(&self) -> bool {
        self.stuck
    }

    pub fn retry_due(&mut self, enabled: bool, now: Instant) -> bool {
        if self.retry_at.is_none_or(|deadline| now < deadline) {
            return false;
        }
        self.retry_at = None;
        enabled && self.active_generation.is_none()
    }

    pub fn stopped(&mut self) {
        self.active_generation = None;
    }

    pub fn disabled(&mut self) {
        self.error = None;
        self.retry_at = None;
        self.started_at = None;
        self.failures = 0;
        self.stalls = 0;
        self.stuck = false;
        self.clear_monitor_error();
    }

    /// Runs the monitor while `on` even if the settings turn it off: a sound
    /// check plays its recording there.
    pub fn force_monitor(&mut self, on: bool) {
        self.monitor_forced = on;
    }

    /// Whether a monitor should run: the user's choice, or a sound check.
    pub fn monitor_wanted(&self, settings: &AudioSettings) -> bool {
        settings.monitor_enabled || self.monitor_forced
    }

    #[cfg(test)]
    pub fn monitor_action<'a>(
        &self,
        settings: &'a AudioSettings,
        defaults: Option<&'a DefaultEndpoints>,
        main_render: Option<&str>,
        attached: Option<MonitorStream<'_>>,
        now: Instant,
    ) -> MonitorAction<'a> {
        self.monitor_action_through(settings, defaults, main_render, attached, None, now)
    }

    /// [`Self::monitor_action`], with the monitor sent to `through.to`
    /// wherever it would play to `through.from`: while the headphone path
    /// runs, the monitor goes to its source instead of the headphones, so
    /// the user hears themselves through the headphone chain too.
    pub fn monitor_action_through<'a>(
        &self,
        settings: &'a AudioSettings,
        defaults: Option<&'a DefaultEndpoints>,
        main_render: Option<&str>,
        attached: Option<MonitorStream<'_>>,
        through: Option<Redirect<'a>>,
        now: Instant,
    ) -> MonitorAction<'a> {
        let Some(main_render) =
            main_render.filter(|_| settings.enabled && self.monitor_wanted(settings))
        else {
            return MonitorAction::Stop;
        };
        let redirect = |id: Option<&'a str>| match through {
            Some(Redirect { from, to }) if id == Some(from) => Some(to),
            _ => id,
        };
        let selected = redirect(settings.monitor_device_id.as_deref());
        let default = defaults.map(|ids| redirect(ids.render.as_deref()));
        let wanted = selected.or(default.flatten());
        let unknown_default = selected.is_none() && default.is_none();
        let follows_same_default = unknown_default && settings.render_device_id.is_none();
        if !settings.muted && (wanted == Some(main_render) || follows_same_default) {
            return MonitorAction::Stop;
        }
        if attached.is_some_and(|stream| {
            !stream.failed
                && self.monitor_selection.as_ref() == Some(&settings.monitor_device_id)
                && endpoint_matches(selected, default, stream.endpoint)
                && (settings.muted || stream.endpoint != main_render)
        }) {
            return MonitorAction::Keep;
        }
        // With audible main output, a fresh default monitor needs a known
        // destination to avoid briefly playing the same signal twice.
        if unknown_default && !settings.muted {
            return MonitorAction::Wait;
        }
        if self.monitor_retry_at.is_some_and(|deadline| now < deadline) {
            return MonitorAction::Wait;
        }
        MonitorAction::Attach(wanted)
    }

    /// Returns whether the opened monitor should be retained. A default may
    /// have appeared during the open, so use the actual endpoint here.
    pub fn monitor_started(
        &mut self,
        settings: &AudioSettings,
        main_render: &str,
        monitor_render: &str,
    ) -> bool {
        self.clear_monitor_error();
        if !settings.muted && main_render == monitor_render {
            return false;
        }
        self.monitor_selection = Some(settings.monitor_device_id.clone());
        true
    }

    pub fn monitor_detached(&mut self) {
        self.monitor_selection = None;
    }

    pub fn devices_changed(&mut self) {
        // A format change can require a fresh monitor on the same endpoint.
        self.monitor_selection = None;
    }

    pub fn monitor_failed(&mut self, error: String, attempted_at: Instant) {
        self.monitor_error = Some(error);
        self.monitor_retry_at = Some(attempted_at + RETRY_INTERVAL);
    }

    pub fn clear_monitor_error(&mut self) {
        self.monitor_error = None;
        self.monitor_retry_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_follows_default_changes_and_keeps_explicit_endpoints() {
        let mut settings = AudioSettings {
            enabled: true,
            ..AudioSettings::default()
        };
        let mut defaults = DefaultEndpoints {
            capture: Some("mic".into()),
            render: Some("speakers".into()),
        };
        let streams = |failed| {
            Some(MainStreams {
                capture: "mic",
                render: "speakers",
                failed,
            })
        };

        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Keep
        );
        defaults.render = Some("headphones".into());
        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Restart
        );
        defaults.render = None;
        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Restart
        );
        settings.render_device_id = Some("speakers".into());
        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Keep
        );
        assert_eq!(
            main_action(&settings, None, streams(false)),
            MainAction::Keep
        );
        assert_eq!(
            main_action(&settings, None, streams(true)),
            MainAction::Restart
        );
        assert_eq!(main_action(&settings, None, None), MainAction::Start);
        settings.enabled = false;
        assert_eq!(
            main_action(&settings, None, streams(false)),
            MainAction::Stop
        );
    }

    const STALL: &str = "the input device stopped responding";
    const MIC: Option<(&str, &str)> = Some(("input", "Mic 1/2 (Interface)"));

    /// Starts, then stalls `after` the start, as a wedged driver does.
    fn stall(lifecycle: &mut Lifecycle, at: Instant, after: Duration) -> Instant {
        let generation = lifecycle.begin_start();
        lifecycle.started(generation, at);
        lifecycle.failed(STALL.into(), MIC, at + after);
        at + after + RETRY_INTERVAL
    }

    #[test]
    fn a_device_that_keeps_stalling_soon_after_starting_is_named_as_stuck() {
        let mut lifecycle = Lifecycle::default();
        let mut now = Instant::now();
        for _ in 1..STUCK_AFTER {
            now = stall(&mut lifecycle, now, Duration::from_secs(5));
            assert!(!lifecycle.is_stuck());
            assert_eq!(lifecycle.error.as_deref(), Some(STALL));
        }
        let failed_at = now + Duration::from_secs(5);
        stall(&mut lifecycle, now, Duration::from_secs(5));
        assert!(lifecycle.is_stuck());
        assert_eq!(
            lifecycle.error.as_deref(),
            Some(
                "the input device 'Mic 1/2 (Interface)' keeps stopping; unplug it and plug it back in, or switch it off and on"
            )
        );
        // Retries slow down, and the error stays up while a retry runs.
        assert_eq!(lifecycle.retry_at, Some(failed_at + STUCK_RETRY_INTERVAL));
        let generation = lifecycle.begin_start();
        lifecycle.started(generation, failed_at + STUCK_RETRY_INTERVAL);
        assert!(lifecycle.error.is_some());
        assert!(!lifecycle.healthy(failed_at + STUCK_RETRY_INTERVAL + STUCK_WINDOW / 2));
        // A run that outlasts the window clears it.
        assert!(lifecycle.healthy(failed_at + STUCK_RETRY_INTERVAL + STUCK_WINDOW));
        assert!(!lifecycle.is_stuck());
        assert!(lifecycle.error.is_none());
        assert!(!lifecycle.healthy(failed_at + STUCK_RETRY_INTERVAL + STUCK_WINDOW * 2));
    }

    #[test]
    fn occasional_stalls_and_other_failures_are_not_stuck() {
        let mut lifecycle = Lifecycle::default();
        let mut now = Instant::now();
        // Stalls after long runs start the count again.
        for _ in 0..STUCK_AFTER * 2 {
            now = stall(&mut lifecycle, now, STUCK_WINDOW);
            assert!(!lifecycle.is_stuck());
        }
        // Another failure in between, such as the device being unplugged, resets the count.
        let mut lifecycle = Lifecycle::default();
        for _ in 1..STUCK_AFTER {
            now = stall(&mut lifecycle, now, Duration::from_secs(1));
        }
        let generation = lifecycle.begin_start();
        lifecycle.started(generation, now);
        lifecycle.failed("failed to open 'Mic': gone".into(), None, now);
        stall(&mut lifecycle, now, Duration::from_secs(1));
        assert!(!lifecycle.is_stuck());
        // A healthy run between stalls resets it too.
        let mut lifecycle = Lifecycle::default();
        for _ in 1..STUCK_AFTER {
            now = stall(&mut lifecycle, now, Duration::from_secs(1));
        }
        let generation = lifecycle.begin_start();
        lifecycle.started(generation, now);
        assert!(!lifecycle.healthy(now + Duration::from_secs(1)));
        assert!(!lifecycle.healthy(now + STUCK_WINDOW));
        lifecycle.failed(
            STALL.into(),
            MIC,
            now + STUCK_WINDOW + Duration::from_secs(1),
        );
        assert!(!lifecycle.is_stuck());
    }

    #[test]
    fn the_first_retries_are_quick_and_a_healthy_run_makes_them_quick_again() {
        let mut lifecycle = Lifecycle::default();
        let mut now = Instant::now();
        let mut waits = Vec::new();
        for _ in 0..5 {
            lifecycle.failed("cannot open the device".into(), None, now);
            waits.push(lifecycle.retry_at.unwrap() - now);
            now = lifecycle.retry_at.unwrap();
        }
        assert_eq!(waits[..3], FIRST_RETRIES);
        assert_eq!(waits[3..], [RETRY_INTERVAL; 2]);
        let generation = lifecycle.begin_start();
        lifecycle.started(generation, now);
        lifecycle.healthy(now + STUCK_WINDOW);
        now += STUCK_WINDOW;
        lifecycle.failed("the ASIO driver's settings changed".into(), None, now);
        assert_eq!(lifecycle.retry_at, Some(now + FIRST_RETRIES[0]));
    }

    #[test]
    fn a_missing_device_is_waited_for_and_then_starts_afresh() {
        let mut lifecycle = Lifecycle::default();
        let now = Instant::now();
        let generation = lifecycle.begin_start();
        lifecycle.started(generation, now);
        lifecycle.waiting("\"Mic\" is not connected".into(), now);
        assert!(!lifecycle.accepts_failure(generation));
        assert_eq!(lifecycle.error.as_deref(), Some("\"Mic\" is not connected"));
        assert_eq!(lifecycle.retry_at, Some(now + WAITING_INTERVAL));
        let generation = lifecycle.begin_start();
        lifecycle.started(generation, now);
        assert!(lifecycle.error.is_none() && lifecycle.retry_at.is_none());
    }

    #[test]
    fn turning_audio_off_forgets_a_stuck_device() {
        let mut lifecycle = Lifecycle::default();
        let mut now = Instant::now();
        for _ in 0..STUCK_AFTER {
            now = stall(&mut lifecycle, now, Duration::from_secs(1));
        }
        assert!(lifecycle.is_stuck());
        lifecycle.disabled();
        assert!(!lifecycle.is_stuck());
        assert!(lifecycle.error.is_none());
    }

    #[test]
    fn only_stall_errors_name_a_device() {
        assert_eq!(
            stalled_device(STALL, "Mic", "Cable"),
            Some(("input", "Mic"))
        );
        assert_eq!(
            stalled_device("the output device stopped responding", "Mic", "Cable"),
            Some(("output", "Cable"))
        );
        assert_eq!(
            stalled_device("failed to open 'Mic': gone", "Mic", "Cable"),
            None
        );
    }

    #[test]
    fn main_retry_and_failure_reports_are_scoped_to_the_active_generation() {
        let mut lifecycle = Lifecycle::default();
        let now = Instant::now();
        let first = lifecycle.begin_start();
        lifecycle.started(first, now);
        assert!(lifecycle.accepts_failure(first));

        lifecycle.failed("device unplugged".into(), None, now);
        assert!(!lifecycle.accepts_failure(first));
        let first_retry = now + FIRST_RETRIES[0];
        assert!(!lifecycle.retry_due(true, first_retry - Duration::from_millis(1)));
        assert!(lifecycle.retry_due(true, first_retry));
        assert!(!lifecycle.retry_due(true, first_retry));

        let second = lifecycle.begin_start();
        lifecycle.started(second, now);
        assert!(!lifecycle.accepts_failure(first));
        assert!(lifecycle.accepts_failure(second));
        assert!(lifecycle.error.is_none());
        lifecycle.stopped();
        assert!(!lifecycle.accepts_failure(second));
        lifecycle.failed("cannot open device".into(), None, now);
        lifecycle.disabled();
        assert!(!lifecycle.retry_due(true, now + RETRY_INTERVAL));
        assert!(lifecycle.error.is_none());
    }

    #[test]
    fn the_monitor_goes_through_the_headphone_chain_while_it_runs() {
        let mut settings = AudioSettings {
            enabled: true,
            monitor_enabled: true,
            render_device_id: Some("mic-cable".into()),
            monitor_device_id: Some("phones".into()),
            ..AudioSettings::default()
        };
        let lifecycle = Lifecycle::default();
        let now = Instant::now();
        let defaults = DefaultEndpoints {
            capture: None,
            render: Some("phones".into()),
        };
        let through = Some(Redirect {
            from: "phones",
            to: "listen-cable",
        });
        let action = |settings: &AudioSettings, through: Option<Redirect<'_>>| {
            format!(
                "{:?}",
                lifecycle.monitor_action_through(
                    settings,
                    Some(&defaults),
                    Some("mic-cable"),
                    None,
                    through,
                    now
                )
            )
        };
        // Chosen headphones, or the Windows default when it is the headphones.
        assert_eq!(
            action(&settings, through),
            format!("{:?}", MonitorAction::Attach(Some("listen-cable")))
        );
        assert_eq!(
            action(&settings, None),
            format!("{:?}", MonitorAction::Attach(Some("phones")))
        );
        settings.monitor_device_id = None;
        assert_eq!(
            action(&settings, through),
            format!("{:?}", MonitorAction::Attach(Some("listen-cable")))
        );
        // Another device is left alone.
        settings.monitor_device_id = Some("speakers".into());
        assert_eq!(
            action(&settings, through),
            format!("{:?}", MonitorAction::Attach(Some("speakers")))
        );
        // An attached monitor moves when the headphone path starts.
        settings.monitor_device_id = Some("phones".into());
        let mut lifecycle = Lifecycle::default();
        assert!(lifecycle.monitor_started(&settings, "mic-cable", "phones"));
        let attached = Some(MonitorStream {
            endpoint: "phones",
            failed: false,
        });
        assert_eq!(
            lifecycle.monitor_action_through(
                &settings,
                Some(&defaults),
                Some("mic-cable"),
                attached,
                None,
                now
            ),
            MonitorAction::Keep
        );
        let attached = Some(MonitorStream {
            endpoint: "phones",
            failed: false,
        });
        assert_eq!(
            lifecycle.monitor_action_through(
                &settings,
                Some(&defaults),
                Some("mic-cable"),
                attached,
                through,
                now
            ),
            MonitorAction::Attach(Some("listen-cable"))
        );
    }

    #[test]
    fn a_sound_check_runs_the_monitor_while_monitoring_is_off() {
        let settings = AudioSettings {
            enabled: true,
            monitor_enabled: false,
            muted: false,
            render_device_id: Some("cable".into()),
            ..AudioSettings::default()
        };
        let mut lifecycle = Lifecycle::default();
        let now = Instant::now();
        let defaults = DefaultEndpoints {
            capture: None,
            render: Some("speakers".into()),
        };
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), None, now),
            MonitorAction::Stop
        );
        lifecycle.force_monitor(true);
        assert!(lifecycle.monitor_wanted(&settings));
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), None, now),
            MonitorAction::Attach(Some("speakers")),
            "the Windows default output"
        );
        // Never into yap's own output while it is heard. (While it is muted
        // the monitor may share it; the sound check refuses a cable itself.)
        let same = DefaultEndpoints {
            capture: None,
            render: Some("cable".into()),
        };
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&same), Some("cable"), None, now),
            MonitorAction::Stop
        );
        lifecycle.force_monitor(false);
        let attached = Some(MonitorStream {
            endpoint: "speakers",
            failed: false,
        });
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached, now),
            MonitorAction::Stop,
            "and off again after"
        );
    }

    #[test]
    fn monitor_follows_default_using_the_monitor_endpoint_only() {
        let settings = AudioSettings {
            enabled: true,
            monitor_enabled: true,
            render_device_id: Some("cable".into()),
            ..AudioSettings::default()
        };
        let mut lifecycle = Lifecycle::default();
        let now = Instant::now();
        let mut defaults = DefaultEndpoints {
            capture: None,
            render: Some("speakers".into()),
        };
        let attached = || {
            Some(MonitorStream {
                endpoint: "speakers",
                failed: false,
            })
        };
        assert!(lifecycle.monitor_started(&settings, "cable", "speakers"));

        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached(), now),
            MonitorAction::Keep
        );
        defaults.render = Some("headphones".into());
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached(), now),
            MonitorAction::Attach(Some("headphones"))
        );
        assert_eq!(
            lifecycle.monitor_action(&settings, None, Some("cable"), attached(), now),
            MonitorAction::Keep
        );
        defaults.render = Some("speakers".into());
        lifecycle.devices_changed();
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached(), now),
            MonitorAction::Attach(Some("speakers"))
        );
    }

    #[test]
    fn monitor_suppresses_audible_main_endpoint_and_recovers_after_failure() {
        let mut settings = AudioSettings {
            enabled: true,
            monitor_enabled: true,
            render_device_id: Some("speakers".into()),
            muted: false,
            ..AudioSettings::default()
        };
        let now = Instant::now();
        let defaults = DefaultEndpoints {
            capture: None,
            render: Some("speakers".into()),
        };
        let mut lifecycle = Lifecycle::default();
        let check = |lifecycle: &Lifecycle, settings: &AudioSettings, now, expected| {
            assert_eq!(
                lifecycle.monitor_action(settings, Some(&defaults), Some("speakers"), None, now),
                expected
            );
        };

        check(&lifecycle, &settings, now, MonitorAction::Stop);
        settings.muted = true;
        check(
            &lifecycle,
            &settings,
            now,
            MonitorAction::Attach(Some("speakers")),
        );
        lifecycle.monitor_failed("monitor unavailable".into(), now);
        check(&lifecycle, &settings, now, MonitorAction::Wait);
        check(
            &lifecycle,
            &settings,
            now + RETRY_INTERVAL,
            MonitorAction::Attach(Some("speakers")),
        );
        assert!(lifecycle.monitor_started(&settings, "speakers", "speakers"));
        assert!(lifecycle.monitor_error.is_none());
        let failed = Some(MonitorStream {
            endpoint: "speakers",
            failed: true,
        });
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("speakers"), failed, now),
            MonitorAction::Attach(Some("speakers"))
        );
        settings.muted = false;
        assert!(!lifecycle.monitor_started(&settings, "speakers", "speakers"));
        settings.monitor_device_id = Some("speakers".into());
        check(&lifecycle, &settings, now, MonitorAction::Stop);
    }

    #[test]
    fn main_follows_capture_default_changes_and_restarts_failed_streams() {
        let mut settings = AudioSettings {
            enabled: true,
            render_device_id: Some("speakers".into()),
            ..AudioSettings::default()
        };
        let mut defaults = DefaultEndpoints {
            capture: Some("mic".into()),
            render: Some("speakers".into()),
        };
        let streams = |failed| {
            Some(MainStreams {
                capture: "mic",
                render: "speakers",
                failed,
            })
        };

        assert_eq!(
            main_action(&settings, Some(&defaults), streams(true)),
            MainAction::Restart
        );
        defaults.capture = Some("headset".into());
        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Restart
        );
        defaults.capture = None;
        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Restart
        );
        settings.capture_device_id = Some("mic".into());
        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Keep
        );
        defaults.capture = Some("headset".into());
        assert_eq!(
            main_action(&settings, Some(&defaults), streams(false)),
            MainAction::Keep
        );
    }

    #[test]
    fn retry_due_while_disabled_consumes_the_deadline() {
        let mut lifecycle = Lifecycle::default();
        let now = Instant::now();
        lifecycle.failed("device unplugged".into(), None, now);

        assert!(!lifecycle.retry_due(false, now + RETRY_INTERVAL));
        assert!(lifecycle.retry_at.is_none());
        assert!(!lifecycle.retry_due(true, now + RETRY_INTERVAL));
    }

    #[test]
    fn disabling_clears_the_monitor_error_and_backoff() {
        let mut lifecycle = Lifecycle::default();
        let now = Instant::now();
        lifecycle.monitor_failed("monitor unavailable".into(), now);

        lifecycle.disabled();

        assert!(lifecycle.monitor_error.is_none());
        assert!(lifecycle.monitor_retry_at.is_none());
    }

    #[test]
    fn monitor_stops_when_audio_monitoring_or_the_main_output_is_off() {
        let lifecycle = Lifecycle::default();
        let now = Instant::now();
        let defaults = DefaultEndpoints {
            capture: None,
            render: Some("headphones".into()),
        };
        let on = AudioSettings {
            enabled: true,
            monitor_enabled: true,
            render_device_id: Some("cable".into()),
            muted: false,
            ..AudioSettings::default()
        };
        let monitor_off = AudioSettings {
            monitor_enabled: false,
            ..on.clone()
        };
        let audio_off = AudioSettings {
            enabled: false,
            ..on.clone()
        };

        assert_eq!(
            lifecycle.monitor_action(&on, Some(&defaults), Some("cable"), None, now),
            MonitorAction::Attach(Some("headphones"))
        );
        assert_eq!(
            lifecycle.monitor_action(&on, Some(&defaults), None, None, now),
            MonitorAction::Stop
        );
        for settings in [&monitor_off, &audio_off] {
            assert_eq!(
                lifecycle.monitor_action(settings, Some(&defaults), Some("cable"), None, now),
                MonitorAction::Stop
            );
        }
    }

    #[test]
    fn monitor_with_an_unknown_default() {
        let lifecycle = Lifecycle::default();
        let now = Instant::now();
        let mut settings = AudioSettings {
            enabled: true,
            monitor_enabled: true,
            render_device_id: Some("cable".into()),
            muted: false,
            ..AudioSettings::default()
        };

        // Audible main output: wait rather than risk playing the signal twice.
        assert_eq!(
            lifecycle.monitor_action(&settings, None, Some("cable"), None, now),
            MonitorAction::Wait
        );
        settings.muted = true;
        assert_eq!(
            lifecycle.monitor_action(&settings, None, Some("cable"), None, now),
            MonitorAction::Attach(None)
        );
        // Main and monitor both follow the same unknown default.
        settings.render_device_id = None;
        assert_eq!(
            lifecycle.monitor_action(&settings, None, Some("cable"), None, now),
            MonitorAction::Attach(None)
        );
        settings.muted = false;
        assert_eq!(
            lifecycle.monitor_action(&settings, None, Some("cable"), None, now),
            MonitorAction::Stop
        );
    }

    #[test]
    fn monitor_reattaches_when_its_selection_changes_or_it_was_detached() {
        let mut settings = AudioSettings {
            enabled: true,
            monitor_enabled: true,
            render_device_id: Some("cable".into()),
            muted: false,
            ..AudioSettings::default()
        };
        let now = Instant::now();
        let defaults = DefaultEndpoints {
            capture: None,
            render: Some("headphones".into()),
        };
        let mut lifecycle = Lifecycle::default();
        let attached = || {
            Some(MonitorStream {
                endpoint: "headphones",
                failed: false,
            })
        };
        assert!(lifecycle.monitor_started(&settings, "cable", "headphones"));
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached(), now),
            MonitorAction::Keep
        );

        // Choosing the default's endpoint explicitly is a new selection.
        settings.monitor_device_id = Some("headphones".into());
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached(), now),
            MonitorAction::Attach(Some("headphones"))
        );
        assert!(lifecycle.monitor_started(&settings, "cable", "headphones"));
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached(), now),
            MonitorAction::Keep
        );

        lifecycle.monitor_detached();
        assert_eq!(
            lifecycle.monitor_action(&settings, Some(&defaults), Some("cable"), attached(), now),
            MonitorAction::Attach(Some("headphones"))
        );
    }

    #[test]
    fn monitor_on_the_main_endpoint_is_kept_only_while_muted() {
        let mut settings = AudioSettings {
            enabled: true,
            monitor_enabled: true,
            render_device_id: Some("speakers".into()),
            muted: true,
            ..AudioSettings::default()
        };
        let now = Instant::now();
        let defaults = DefaultEndpoints {
            capture: None,
            render: Some("speakers".into()),
        };
        let mut lifecycle = Lifecycle::default();
        let attached = || {
            Some(MonitorStream {
                endpoint: "speakers",
                failed: false,
            })
        };
        assert!(lifecycle.monitor_started(&settings, "speakers", "speakers"));

        assert_eq!(
            lifecycle.monitor_action(
                &settings,
                Some(&defaults),
                Some("speakers"),
                attached(),
                now
            ),
            MonitorAction::Keep
        );
        assert_eq!(
            lifecycle.monitor_action(&settings, None, Some("speakers"), attached(), now),
            MonitorAction::Keep
        );
        settings.muted = false;
        assert_eq!(
            lifecycle.monitor_action(
                &settings,
                Some(&defaults),
                Some("speakers"),
                attached(),
                now
            ),
            MonitorAction::Stop
        );
        // With the default unknown, an audible duplicate is not kept either.
        assert_eq!(
            lifecycle.monitor_action(&settings, None, Some("speakers"), attached(), now),
            MonitorAction::Wait
        );
    }
}
