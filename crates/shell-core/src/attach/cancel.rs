//! Ending a seal early from any thread: its reader and its worker at once.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::SealError;

/// Ends a [`seal_file`](super::seal_file) or [`seal_in_worker`](super::seal_in_worker) early:
/// the open or read in progress is cancelled, a started worker is ended, and the call returns
/// [`SealError::Cancelled`]. Its clones cancel the same seal.
#[derive(Clone, Default)]
pub struct SealCancel(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    cancelled: bool,
    /// Wakes the seal's current wait.
    wake: Option<Box<dyn FnOnce() + Send>>,
}

impl SealCancel {
    /// A seal not cancelled yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels the seal and wakes its wait. Cancelling again does nothing more.
    pub fn cancel(&self) {
        let wake = {
            let mut state = self.state();
            state.cancelled = true;
            state.wake.take()
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    pub(super) fn cancelled(&self) -> bool {
        self.state().cancelled
    }

    /// Calls `wake` at a cancel while the returned guard lives, or now when already cancelled.
    pub(super) fn waking(&self, wake: impl FnOnce() + Send + 'static) -> Waking<'_> {
        let mut state = self.state();
        if state.cancelled {
            drop(state);
            wake();
        } else {
            state.wake = Some(Box::new(wake));
        }
        Waking(self)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for SealCancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SealCancel")
            .field(&self.cancelled())
            .finish()
    }
}

/// Drops the wake its [`SealCancel::waking`] set.
pub(super) struct Waking<'a>(&'a SealCancel);

impl Drop for Waking<'_> {
    fn drop(&mut self) {
        self.0.state().wake = None;
    }
}

/// When a seal stops early: at its deadline or at a cancel.
#[derive(Clone, Debug)]
pub(super) struct Stop {
    pub(super) deadline: Instant,
    pub(super) cancel: SealCancel,
}

impl Stop {
    /// The time left, none once the deadline has passed or the seal was cancelled.
    pub(super) fn left(&self) -> Option<Duration> {
        let left = self.deadline.checked_duration_since(Instant::now())?;
        (!left.is_zero() && !self.cancel.cancelled()).then_some(left)
    }

    /// Why the seal stopped: `Cancelled` once cancelled, else `TimedOut`.
    pub(super) fn stopped(&self) -> SealError {
        if self.cancel.cancelled() {
            SealError::Cancelled
        } else {
            SealError::TimedOut
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::{SealCancel, Stop};
    use crate::attach::SealError;

    #[test]
    fn a_cancel_wakes_the_wait_set_before_it_and_one_set_after_it_at_once() {
        let cancel = SealCancel::new();
        let (woke, woken) = mpsc::channel();
        let before = woke.clone();
        let waking = cancel.waking(move || before.send("before").expect("the test waits"));
        cancel.cancel();
        drop(waking);
        drop(cancel.waking(move || woke.send("after").expect("the test waits")));
        assert_eq!(woken.try_iter().collect::<Vec<_>>(), ["before", "after"]);
    }

    #[test]
    fn a_dropped_wake_is_never_called() {
        let cancel = SealCancel::new();
        drop(cancel.waking(|| panic!("woken after its wait ended")));
        cancel.cancel();
    }

    #[test]
    fn a_stop_has_time_left_until_its_deadline_or_a_cancel() {
        let stop = Stop {
            deadline: Instant::now() + Duration::from_secs(30),
            cancel: SealCancel::new(),
        };
        assert!(
            stop.left()
                .is_some_and(|left| left > Duration::from_secs(20))
        );
        assert_eq!(stop.stopped(), SealError::TimedOut);
        stop.cancel.cancel();
        assert_eq!((stop.left(), stop.stopped()), (None, SealError::Cancelled));
        let past = Stop {
            deadline: Instant::now(),
            cancel: SealCancel::new(),
        };
        assert_eq!((past.left(), past.stopped()), (None, SealError::TimedOut));
    }
}
