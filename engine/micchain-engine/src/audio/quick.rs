//! What must not wait for the controller. It does one thing at a time, and
//! loading a plugin or opening a device can take seconds.

use std::sync::{Mutex, MutexGuard, PoisonError};

use micchain_core::passthrough::MuteSwitch;

use super::AudioState;

#[derive(Default)]
pub(super) struct Quick {
    mute: Mutex<Mute>,
    last: Mutex<Option<AudioState>>,
}

#[derive(Default)]
struct Mute {
    /// Asked for, while the change to the settings still waits its turn.
    wanted: Option<bool>,
    /// Mutes the running path.
    switch: Option<MuteSwitch>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Quick {
    /// Mutes or unmutes at once, ahead of the change to the settings.
    pub(super) fn mute(&self, muted: bool) {
        let mut mute = lock(&self.mute);
        mute.wanted = Some(muted);
        if let Some(switch) = &mute.switch {
            switch.set(muted);
        }
    }

    /// The change to `asked` had its turn.
    pub(super) fn settled(&self, asked: bool) {
        let mut mute = lock(&self.mute);
        if mute.wanted == Some(asked) {
            mute.wanted = None;
        }
    }

    /// Whether to be muted, where the settings say `saved`.
    pub(super) fn muted(&self, saved: bool) -> bool {
        lock(&self.mute).wanted.unwrap_or(saved)
    }

    /// The path that runs from now on. It opened with an earlier answer, so
    /// it is given the current one.
    pub(super) fn running(&self, switch: MuteSwitch, saved: bool) {
        let mut mute = lock(&self.mute);
        switch.set(mute.wanted.unwrap_or(saved));
        mute.switch = Some(switch);
    }

    pub(super) fn stopped(&self) {
        lock(&self.mute).switch = None;
    }

    pub(super) fn publish(&self, state: &AudioState) {
        *lock(&self.last) = Some(state.clone());
    }

    /// The state last published.
    pub(super) fn last(&self) -> Option<AudioState> {
        lock(&self.last).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mute_counts_before_the_settings_have_it() {
        let quick = Quick::default();
        assert!(!quick.muted(false));
        quick.mute(true);
        assert!(quick.muted(false));
        // An older request to unmute has its turn; the newer one stands.
        quick.settled(false);
        assert!(quick.muted(false));
        quick.settled(true);
        assert!(!quick.muted(false));
    }
}
