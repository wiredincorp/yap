//! Waiting for work that Windows or a driver may never finish. Opening and
//! closing audio devices normally takes well under a second, but a driver
//! that hangs would otherwise hold up everything the engine does.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::oneshot;

/// Why there is no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GaveUp {
    /// Still going when the time was up. What it returns later is dropped.
    TooSlow,
    /// It ended without a result.
    Crashed,
}

/// Runs work on blocking threads and remembers what was given up on.
#[derive(Default, Clone)]
pub struct Patience {
    going: Arc<AtomicUsize>,
}

struct Going(Arc<AtomicUsize>);

impl Drop for Going {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Patience {
    /// Whether work is still going. While nothing awaits [`Self::run`], that
    /// is work that was given up on.
    pub fn busy(&self) -> bool {
        self.going.load(Ordering::Acquire) > 0
    }

    pub async fn run<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, GaveUp> {
        self.going.fetch_add(1, Ordering::AcqRel);
        let going = Going(Arc::clone(&self.going));
        let (done, result) = oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let value = work();
            if done.is_closed() {
                // Nobody waits any more. Closing what was opened is part of
                // the work, so it counts as going until that is done.
                drop(value);
                drop(going);
            } else {
                drop(going);
                let _ = done.send(value);
            }
        });
        match tokio::time::timeout(limit, result).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => Err(GaveUp::Crashed),
            Err(_) => Err(GaveUp::TooSlow),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;

    struct Opened(Arc<AtomicBool>);

    impl Drop for Opened {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[tokio::test]
    async fn work_that_hangs_is_given_up_on_and_its_late_result_closed() {
        let patience = Patience::default();
        assert_eq!(patience.run(Duration::from_secs(5), || 7).await, Ok(7));
        assert!(!patience.busy());

        let closed = Arc::new(AtomicBool::new(false));
        let (release, held) = mpsc::channel::<()>();
        let opened = Opened(Arc::clone(&closed));
        let result = patience
            .run(Duration::from_millis(20), move || {
                let _ = held.recv();
                opened
            })
            .await;
        assert_eq!(result.err(), Some(GaveUp::TooSlow));
        assert!(patience.busy());

        release.send(()).unwrap();
        for _ in 0..500 {
            if !patience.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!patience.busy());
        assert!(closed.load(Ordering::Acquire));
    }
}
