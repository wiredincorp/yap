//! Gain lock: keeps the Windows level of the input where the user left it.
//!
//! Chat apps with automatic gain (and some games and drivers) move the
//! Windows level of the microphone while they run, which fights the chain
//! yap puts after it. With the lock on, yap watches the input endpoint's
//! volume (`IAudioEndpointVolume` change notifications) and puts the user's
//! level back each time something else moves it.
//!
//! The level is Windows' own 0 to 1 slider value, the percentage Sound
//! settings shows. Mute is left alone: muting the microphone in Windows is a
//! deliberate act, not an app's automatic gain.
//!
//! [`hold`] is the whole policy and takes any [`EndpointLevel`], so it is
//! tested with a stand-in; [`GainLock`] runs it on its own thread against a
//! real endpoint. Nothing here runs on an audio thread.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, HSTRING, implement};

use crate::com::{ComApartment, describe};

/// Levels this close to the held one count as the same: Windows stores the
/// level in dB and rounds it on the way back to a slider value.
pub const TOLERANCE: f32 = 0.005;

/// The soonest yap puts the level back after it last did. Apps with automatic
/// gain move the level many times a second; this keeps yap from answering
/// each step while still restoring within a tenth of a second.
pub const MIN_RESTORE_INTERVAL: Duration = Duration::from_millis(100);

/// Tags yap's own level changes, so their notifications are not mistaken for
/// another app's.
pub const YAP_CONTEXT: GUID = GUID::from_u128(0x5f0c_8d1e_3a47_4b52_9e61_7c2d_a4b8_f903);

/// One endpoint's Windows level.
pub trait EndpointLevel {
    /// The level now, 0 to 1.
    fn level(&self) -> Result<f32, String>;
    /// Sets the level, marked as yap's change ([`YAP_CONTEXT`]).
    fn set_level(&self, level: f32) -> Result<(), String>;
}

/// What the watcher hears.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Notice {
    /// The level changed to `level`; `ours` when yap made the change.
    Changed { level: f32, ours: bool },
    /// Stop holding.
    Stop,
}

/// What the lock reports.
#[derive(Debug, Clone, PartialEq)]
pub enum LockEvent {
    /// The lock holds `level`. `adopted` when it was read from the device
    /// because no level was saved for it.
    Holding { level: f32, adopted: bool },
    /// Something else set the level to `from`; yap put back `to`.
    Restored { from: f32, to: f32 },
    /// The level could not be read or set. Reported once per distinct error.
    Failed(String),
}

/// Holds `target` (or, when `None`, the level the endpoint has now) until a
/// [`Notice::Stop`] arrives or every sender is gone. Restores at most once per
/// `min_interval`, and the level it restores is read fresh at that moment, so
/// a burst of changes costs one restore.
pub fn hold(
    endpoint: &impl EndpointLevel,
    target: Option<f32>,
    notices: &Receiver<Notice>,
    min_interval: Duration,
    report: &mut dyn FnMut(LockEvent),
) {
    let mut last_error: Option<String> = None;
    let mut fail = |error: String, report: &mut dyn FnMut(LockEvent)| {
        if last_error.as_deref() != Some(error.as_str()) {
            last_error = Some(error.clone());
            report(LockEvent::Failed(error));
        }
    };
    let (target, adopted) = match target {
        Some(level) if level.is_finite() => (level.clamp(0.0, 1.0), false),
        _ => match endpoint.level() {
            Ok(level) => (level, true),
            Err(error) => {
                fail(error, report);
                return;
            }
        },
    };
    report(LockEvent::Holding {
        level: target,
        adopted,
    });

    // The level may have moved while yap was not watching: check at once.
    let mut due = Some(Instant::now());
    let mut last_restore: Option<Instant> = None;
    loop {
        if let Some(at) = due {
            let wait = at.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                due = None;
                match endpoint.level() {
                    Ok(level) if differs(level, target) => match endpoint.set_level(target) {
                        Ok(()) => {
                            last_restore = Some(Instant::now());
                            report(LockEvent::Restored {
                                from: level,
                                to: target,
                            });
                        }
                        Err(error) => fail(error, report),
                    },
                    Ok(_) => {}
                    Err(error) => fail(error, report),
                }
                continue;
            }
            match notices.recv_timeout(wait) {
                Ok(notice) => {
                    if !note(notice, target, &mut due, last_restore, min_interval) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match notices.recv() {
                Ok(notice) => {
                    if !note(notice, target, &mut due, last_restore, min_interval) {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    }
}

/// Folds one notice into when the next restore is due. `false` to stop.
fn note(
    notice: Notice,
    target: f32,
    due: &mut Option<Instant>,
    last_restore: Option<Instant>,
    min_interval: Duration,
) -> bool {
    match notice {
        Notice::Stop => false,
        // yap's own restore; the level it set is the target.
        Notice::Changed { ours: true, .. } => true,
        Notice::Changed { level, .. } if !differs(level, target) => {
            // Moved back by itself (or by the user, to the same level).
            *due = None;
            true
        }
        Notice::Changed { .. } => {
            if due.is_none() {
                let now = Instant::now();
                *due = Some(match last_restore {
                    Some(at) => (at + min_interval).max(now),
                    None => now,
                });
            }
            true
        }
    }
}

fn differs(level: f32, target: f32) -> bool {
    (level - target).abs() > TOLERANCE
}

/// The lock on one input endpoint, on its own thread. Dropping it stops
/// watching; the level stays where it is.
pub struct GainLock {
    notices: Sender<Notice>,
    thread: Option<JoinHandle<()>>,
}

impl GainLock {
    /// Starts holding `target` on endpoint `device_id`, or the level it has
    /// now when `target` is `None`. `report` is called on the lock's thread.
    pub fn start(
        device_id: String,
        target: Option<f32>,
        mut report: impl FnMut(LockEvent) + Send + 'static,
    ) -> Result<Self, String> {
        let (notices, inbox) = mpsc::channel();
        let sender = notices.clone();
        let thread = thread::Builder::new()
            .name("yap-gain-lock".into())
            .spawn(move || {
                if let Err(error) = watch(&device_id, target, sender, &inbox, &mut report) {
                    report(LockEvent::Failed(error));
                }
            })
            .map_err(|error| format!("could not start the gain lock: {error}"))?;
        Ok(Self {
            notices,
            thread: Some(thread),
        })
    }
}

impl Drop for GainLock {
    fn drop(&mut self) {
        let _ = self.notices.send(Notice::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn watch(
    device_id: &str,
    target: Option<f32>,
    sender: Sender<Notice>,
    notices: &Receiver<Notice>,
    report: &mut dyn FnMut(LockEvent),
) -> Result<(), String> {
    let _apartment = ComApartment::enter()?;
    // SAFETY: COM is initialized on this thread for the lifetime of `_apartment`;
    // every object below is created and used on it.
    let volume: IAudioEndpointVolume = unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| format!("the device list is unavailable: {}", describe(&error)))?;
        let device = enumerator
            .GetDevice(&HSTRING::from(device_id))
            .map_err(|error| format!("the input is unavailable: {}", describe(&error)))?;
        device
            .Activate(CLSCTX_ALL, None)
            .map_err(|error| format!("the input has no Windows level: {}", describe(&error)))?
    };
    let callback: IAudioEndpointVolumeCallback = VolumeNotifier { sender }.into();
    // SAFETY: `callback` stays alive until it is unregistered below.
    unsafe { volume.RegisterControlChangeNotify(&callback) }.map_err(|error| {
        format!(
            "Windows will not report the input's level: {}",
            describe(&error)
        )
    })?;
    hold(
        &WindowsLevel(&volume),
        target,
        notices,
        MIN_RESTORE_INTERVAL,
        report,
    );
    // SAFETY: the same callback that was registered above.
    let _ = unsafe { volume.UnregisterControlChangeNotify(&callback) };
    Ok(())
}

struct WindowsLevel<'a>(&'a IAudioEndpointVolume);

impl EndpointLevel for WindowsLevel<'_> {
    fn level(&self) -> Result<f32, String> {
        // SAFETY: COM call on the thread that activated the interface.
        unsafe { self.0.GetMasterVolumeLevelScalar() }
            .map_err(|error| format!("could not read the input's level: {}", describe(&error)))
    }

    fn set_level(&self, level: f32) -> Result<(), String> {
        // SAFETY: as above; the context GUID outlives the call.
        unsafe { self.0.SetMasterVolumeLevelScalar(level, &YAP_CONTEXT) }
            .map_err(|error| format!("could not set the input's level: {}", describe(&error)))
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeNotifier {
    sender: Sender<Notice>,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeNotifier_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        // SAFETY: Windows passes a valid notification for the duration of the call.
        if let Some(data) = unsafe { data.as_ref() } {
            let _ = self.sender.send(Notice::Changed {
                level: data.fMasterVolume,
                ours: data.guidEventContext == YAP_CONTEXT,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::{Arc, Mutex};

    /// A stand-in endpoint: no Windows level is read or changed by these tests.
    #[derive(Default)]
    struct FakeLevel {
        level: Cell<f32>,
        sets: RefCell<Vec<f32>>,
        fail_reads: Cell<bool>,
        fail_sets: Cell<bool>,
    }

    impl FakeLevel {
        fn at(level: f32) -> Self {
            let fake = Self::default();
            fake.level.set(level);
            fake
        }
    }

    impl EndpointLevel for FakeLevel {
        fn level(&self) -> Result<f32, String> {
            if self.fail_reads.get() {
                return Err("read failed".into());
            }
            Ok(self.level.get())
        }
        fn set_level(&self, level: f32) -> Result<(), String> {
            if self.fail_sets.get() {
                return Err("set failed".into());
            }
            self.level.set(level);
            self.sets.borrow_mut().push(level);
            Ok(())
        }
    }

    fn run(
        fake: &FakeLevel,
        target: Option<f32>,
        notices: Vec<Notice>,
        interval: Duration,
    ) -> Vec<LockEvent> {
        let (sender, inbox) = mpsc::channel();
        for notice in notices {
            sender.send(notice).unwrap();
        }
        drop(sender);
        let mut events = Vec::new();
        hold(fake, target, &inbox, interval, &mut |event| {
            events.push(event)
        });
        events
    }

    #[test]
    fn without_a_saved_level_it_holds_the_one_the_input_has() {
        let fake = FakeLevel::at(0.72);
        let events = run(&fake, None, vec![], Duration::ZERO);
        assert_eq!(
            events,
            [LockEvent::Holding {
                level: 0.72,
                adopted: true
            }]
        );
        assert!(fake.sets.borrow().is_empty(), "nothing to put back");
    }

    #[test]
    fn a_level_changed_while_yap_was_not_watching_is_put_back_at_once() {
        let fake = FakeLevel::at(0.30);
        let events = run(&fake, Some(0.80), vec![], Duration::ZERO);
        assert_eq!(
            events,
            [
                LockEvent::Holding {
                    level: 0.80,
                    adopted: false
                },
                LockEvent::Restored {
                    from: 0.30,
                    to: 0.80
                },
            ]
        );
        assert_eq!(*fake.sets.borrow(), [0.80]);
    }

    #[test]
    fn another_apps_change_is_put_back_and_yaps_own_is_not_answered() {
        let fake = FakeLevel::at(0.50);
        let (sender, inbox) = mpsc::channel();
        let mut events = Vec::new();
        // The app lowers the level; the notice that yap's restore causes
        // comes back marked as yap's.
        fake.level.set(0.20);
        sender
            .send(Notice::Changed {
                level: 0.20,
                ours: false,
            })
            .unwrap();
        sender
            .send(Notice::Changed {
                level: 0.50,
                ours: true,
            })
            .unwrap();
        drop(sender);
        hold(&fake, Some(0.50), &inbox, Duration::ZERO, &mut |event| {
            events.push(event)
        });
        assert_eq!(
            events,
            [
                LockEvent::Holding {
                    level: 0.50,
                    adopted: false
                },
                LockEvent::Restored {
                    from: 0.20,
                    to: 0.50
                },
            ]
        );
        assert_eq!(*fake.sets.borrow(), [0.50]);
    }

    #[test]
    fn small_rounding_differences_are_left_alone() {
        let fake = FakeLevel::at(0.501);
        let events = run(
            &fake,
            Some(0.50),
            vec![Notice::Changed {
                level: 0.503,
                ours: false,
            }],
            Duration::ZERO,
        );
        assert_eq!(events.len(), 1, "only Holding: {events:?}");
        assert!(fake.sets.borrow().is_empty());
    }

    #[test]
    fn a_burst_of_changes_costs_one_restore_per_interval() {
        // A shared fake, so another thread can play the app with automatic
        // gain while the lock runs.
        struct Shared(Arc<Mutex<(f32, Vec<f32>)>>);
        impl EndpointLevel for Shared {
            fn level(&self) -> Result<f32, String> {
                Ok(self.0.lock().unwrap().0)
            }
            fn set_level(&self, level: f32) -> Result<(), String> {
                let mut inner = self.0.lock().unwrap();
                inner.0 = level;
                inner.1.push(level);
                Ok(())
            }
        }
        let interval = Duration::from_millis(150);
        let state = Arc::new(Mutex::new((0.6, Vec::new())));
        let endpoint = Shared(Arc::clone(&state));
        let (sender, inbox) = mpsc::channel();
        let app = {
            let state = Arc::clone(&state);
            thread::spawn(move || {
                // Twenty steps down, as automatic gain does. A busy machine can
                // stretch the few ms this takes, so the burst is timed.
                let began = Instant::now();
                for step in 1..=20 {
                    let level = 0.6 - step as f32 * 0.01;
                    state.lock().unwrap().0 = level;
                    sender.send(Notice::Changed { level, ours: false }).unwrap();
                    thread::sleep(Duration::from_millis(1));
                }
                let burst = began.elapsed();
                // Long enough for the last restore, however late it runs.
                let deadline = Instant::now() + Duration::from_secs(20);
                while state.lock().unwrap().0 != 0.6 && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                sender.send(Notice::Stop).unwrap();
                burst
            })
        };
        let mut events = Vec::new();
        hold(&endpoint, Some(0.6), &inbox, interval, &mut |event| {
            events.push(event)
        });
        let burst = app.join().unwrap();
        let restores = events
            .iter()
            .filter(|event| matches!(event, LockEvent::Restored { .. }))
            .count();
        // The first at once, one per interval while it lasts, and a last one.
        let most = 2 + (burst.as_millis() / interval.as_millis()) as usize;
        assert!(
            (1..=most).contains(&restores),
            "a burst of {burst:?} costs at most {most} restores, not one per step: {events:?}"
        );
        let (level, _) = &*state.lock().unwrap();
        assert_eq!(*level, 0.6, "the user's level is back once the app stops");
    }

    #[test]
    fn stop_ends_the_lock_even_with_a_restore_due() {
        let fake = FakeLevel::at(0.5);
        let (sender, inbox) = mpsc::channel();
        sender
            .send(Notice::Changed {
                level: 0.1,
                ours: false,
            })
            .unwrap();
        sender.send(Notice::Stop).unwrap();
        let mut events = Vec::new();
        let started = Instant::now();
        // A long interval: the first restore is at once, the next would wait.
        fake.level.set(0.1);
        hold(
            &fake,
            Some(0.5),
            &inbox,
            Duration::from_secs(30),
            &mut |event| events.push(event),
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(sender);
    }

    #[test]
    fn errors_are_reported_once_and_the_lock_keeps_going() {
        let fake = FakeLevel::at(0.2);
        fake.fail_sets.set(true);
        let notices = (0..3)
            .map(|_| Notice::Changed {
                level: 0.2,
                ours: false,
            })
            .collect();
        let events = run(&fake, Some(0.5), notices, Duration::ZERO);
        let failures = events
            .iter()
            .filter(|event| matches!(event, LockEvent::Failed(_)))
            .count();
        assert_eq!(failures, 1, "{events:?}");
    }

    #[test]
    fn an_unreadable_input_without_a_saved_level_is_not_held() {
        let fake = FakeLevel::at(0.2);
        fake.fail_reads.set(true);
        let events = run(&fake, None, vec![], Duration::ZERO);
        assert_eq!(events, [LockEvent::Failed("read failed".into())]);
    }

    #[test]
    fn a_saved_level_out_of_range_is_clamped() {
        let fake = FakeLevel::at(1.0);
        let events = run(&fake, Some(1.7), vec![], Duration::ZERO);
        assert_eq!(
            events,
            [LockEvent::Holding {
                level: 1.0,
                adopted: false
            }]
        );
    }
}
