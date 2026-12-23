//! Notices a plugin that has stopped answering, so that it costs the user
//! that plugin and not the whole app.
//!
//! Every plugin shares one thread, and any call into one may take forever: a
//! licence window nobody answers, a server that is down, a deadlock. Requests
//! to the thread therefore give up after a while ([`Health::missed`]), and
//! later ones fail at once until the thread works again.
//!
//! An editor shown inside the app's window is worse still. Windows ties the
//! input of a parent and a child window together even across processes, so a
//! plugin that hangs would freeze the app. [`watch`] unties them.

use std::cell::OnceCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};

use super::crash::CrashSite;
use super::editor;
use crate::{info, warn};

/// What requests get while the plugin thread is stuck in an earlier one.
pub const STALLED: &str =
    "Waiting for a plugin that isn't responding. It may have a window open that needs an answer.";

const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Looks without a sign of life before the thread counts as hung.
const HUNG_AFTER: u32 = 6;

thread_local! {
    static OWN: OnceCell<Arc<Health>> = const { OnceCell::new() };
}

#[derive(Default)]
pub(super) struct Health {
    thread: AtomicU64,
    /// Counts the times the thread was free to run requests.
    served: AtomicU64,
    /// Counts the times it handled any message, also inside a plugin's dialog.
    pumped: AtomicU64,
    /// `served` plus one when a request went unanswered; 0 for never.
    missed_at: AtomicU64,
    hung: AtomicBool,
    /// The instance it hangs in, as [`super::crash::crash_key`]; 0 when unknown.
    hung_in: AtomicU64,
}

impl Health {
    /// Called by the plugin thread itself, once.
    pub(super) fn adopt(self: &Arc<Self>) {
        // SAFETY: only reads the caller's own thread ID.
        let id = unsafe { GetCurrentThreadId() };
        self.thread.store(u64::from(id), Ordering::Release);
        OWN.with(|own| {
            let _ = own.set(Arc::clone(self));
        });
    }

    /// The plugin thread handled a message.
    pub(super) fn beat() {
        OWN.with(|own| {
            if let Some(health) = own.get() {
                health.pumped.fetch_add(1, Ordering::Release);
            }
        });
    }

    /// The plugin thread is about to run the requests that wait for it.
    pub(super) fn serving() {
        OWN.with(|own| {
            if let Some(health) = own.get() {
                health.served.fetch_add(1, Ordering::Release);
            }
        });
    }

    /// A request was given up on.
    pub(super) fn missed(&self) {
        let served = self.served.load(Ordering::Acquire);
        self.missed_at.store(served + 1, Ordering::Release);
    }

    /// Whether the thread is still in the request that was given up on.
    pub(super) fn stalled(&self) -> bool {
        self.missed_at.load(Ordering::Acquire) == self.served.load(Ordering::Acquire) + 1
    }

    /// The instance the thread hangs in (0 when unknown), while it does.
    pub(super) fn hung_in(&self) -> Option<u64> {
        self.hung
            .load(Ordering::Acquire)
            .then(|| self.hung_in.load(Ordering::Acquire))
    }
}

/// Starts looking after the plugin thread, until it is gone.
pub(super) fn watch(health: Weak<Health>, site: Arc<CrashSite>) {
    let _ = thread::Builder::new()
        .name("yap-plugin-watch".into())
        .spawn(move || {
            let (mut last, mut quiet) = (0, 0);
            // Threads whose input was untied from the plugin thread's.
            let mut untied: Vec<u32> = Vec::new();
            loop {
                thread::sleep(LOOK_EVERY);
                let Some(health) = health.upgrade() else {
                    return;
                };
                let now = health.pumped.load(Ordering::Acquire);
                let plugins = health.thread.load(Ordering::Acquire) as u32;
                if now != last {
                    (last, quiet) = (now, 0);
                    if health.hung.swap(false, Ordering::AcqRel) {
                        info!("the plugin thread responds again");
                        for app in untied.drain(..) {
                            // SAFETY: ties two threads' input; fails for one that ended.
                            unsafe {
                                let _ = AttachThreadInput(plugins, app, true);
                            }
                        }
                    }
                    continue;
                }
                quiet += 1;
                if quiet < HUNG_AFTER {
                    continue;
                }
                if quiet == HUNG_AFTER {
                    health
                        .hung_in
                        .store(site.current().plugin, Ordering::Release);
                    health.hung.store(true, Ordering::Release);
                    warn!("a plugin has not responded for 3 seconds; audio keeps running");
                }
                for app in editor::parent_threads() {
                    if !untied.contains(&app) {
                        // SAFETY: as above.
                        unsafe {
                            let _ = AttachThreadInput(plugins, app, false);
                        }
                        untied.push(app);
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missed_request_stalls_the_thread_until_it_serves_again() {
        let health = Arc::new(Health::default());
        assert!(!health.stalled());
        health.adopt();
        Health::serving();
        assert!(!health.stalled());
        health.missed();
        assert!(health.stalled());
        // A dialog's own messages are no sign that requests run again.
        Health::beat();
        assert!(health.stalled());
        Health::serving();
        assert!(!health.stalled());
    }
}
