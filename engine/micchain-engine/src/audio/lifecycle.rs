use std::time::Duration;
use tokio::time::Instant;

use super::AudioSettings;

pub(super) const RETRY_INTERVAL: Duration = Duration::from_secs(2);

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
}

impl Lifecycle {
    pub fn begin_start(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub fn started(&mut self, generation: u64) {
        self.active_generation = Some(generation);
        self.error = None;
        self.retry_at = None;
    }

    pub fn accepts_failure(&self, generation: u64) -> bool {
        self.active_generation == Some(generation)
    }

    pub fn failed(&mut self, error: String, now: Instant) {
        self.active_generation = None;
        self.error = Some(error);
        self.retry_at = Some(now + RETRY_INTERVAL);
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
        self.clear_monitor_error();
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
            main_render.filter(|_| settings.enabled && settings.monitor_enabled)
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

    #[test]
    fn main_retry_and_failure_reports_are_scoped_to_the_active_generation() {
        let mut lifecycle = Lifecycle::default();
        let now = Instant::now();
        let first = lifecycle.begin_start();
        lifecycle.started(first);
        assert!(lifecycle.accepts_failure(first));

        lifecycle.failed("device unplugged".into(), now);
        assert!(!lifecycle.accepts_failure(first));
        assert!(!lifecycle.retry_due(true, now + RETRY_INTERVAL - Duration::from_millis(1)));
        assert!(lifecycle.retry_due(true, now + RETRY_INTERVAL));
        assert!(!lifecycle.retry_due(true, now + RETRY_INTERVAL));

        let second = lifecycle.begin_start();
        lifecycle.started(second);
        assert!(!lifecycle.accepts_failure(first));
        assert!(lifecycle.accepts_failure(second));
        assert!(lifecycle.error.is_none());
        lifecycle.stopped();
        assert!(!lifecycle.accepts_failure(second));
        lifecycle.failed("cannot open device".into(), now);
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
        lifecycle.failed("device unplugged".into(), now);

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
