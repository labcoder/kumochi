//! What every call to a contained worker shares: ending it early from any thread, and one request
//! and reply over its pipes that can't outlast the call.

use std::io::{self, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Ends a call to a worker early: what it waits on is cancelled, a started worker is ended, and
/// the call returns that it was cancelled. Its clones cancel the same call.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    cancelled: bool,
    /// Wakes the call's current wait.
    wake: Option<Box<dyn FnOnce() + Send>>,
}

impl Cancel {
    /// A call not cancelled yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels the call and wakes its wait. Cancelling again does nothing more.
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

    /// Whether the call was cancelled.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.state().cancelled
    }

    /// Calls `wake` at a cancel while the returned guard lives, or now when already cancelled.
    pub(crate) fn waking(&self, wake: impl FnOnce() + Send + 'static) -> Waking<'_> {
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

impl std::fmt::Debug for Cancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Cancel").field(&self.cancelled()).finish()
    }
}

/// Drops the wake its [`Cancel::waking`] set.
pub(crate) struct Waking<'a>(&'a Cancel);

impl Drop for Waking<'_> {
    fn drop(&mut self) {
        self.0.state().wake = None;
    }
}

/// When a call stops early: at its deadline or at a cancel.
#[derive(Clone, Debug)]
pub(crate) struct Stop {
    pub(crate) deadline: Instant,
    pub(crate) cancel: Cancel,
}

impl Stop {
    /// The time left, none once the deadline has passed or the call was cancelled.
    pub(crate) fn left(&self) -> Option<Duration> {
        let left = self.deadline.checked_duration_since(Instant::now())?;
        (!left.is_zero() && !self.cancel.cancelled()).then_some(left)
    }

    /// Why the call stopped: `Cancelled` once cancelled, else `TimedOut`.
    pub(crate) fn stopped<E: From<Stopped>>(&self) -> E {
        if self.cancel.cancelled() {
            Stopped::Cancelled.into()
        } else {
            Stopped::TimedOut.into()
        }
    }
}

/// Why a call stopped early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    TimedOut,
    Cancelled,
}

/// What ends a started worker, and whether it has exited.
pub(crate) trait End: Sync {
    /// Ends the worker now, which closes its ends of the pipes. It may take seconds, and the pipes
    /// may outlast it.
    fn end(&self);
    /// Whether the worker exited within `wait`.
    fn ended_within(&self, wait: Duration) -> bool;

    /// Whether a complete seal may be published. Windows keeps it and ends a lingering
    /// job. Mac requires a timely clean exit; on refusal the caller ends the worker.
    fn accept_seal(&self, _: &Stop, grace: Duration) -> bool {
        if !self.ended_within(grace) {
            self.end();
        }
        true
    }
}

/// Why a worker's reply isn't whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    /// A thread this side needs didn't start.
    Unavailable,
    /// The worker ended early, broke the exchange or never took the request.
    Lost,
    /// The call's [`Stop`] came first.
    Stopped,
}

/// Writes one request with `write` while reading its reply with `read`. A watchdog ends the worker
/// at `stop` and stays armed until both are over; a broken reply ends it at once. It leaves a
/// worker that replied whole running: the caller decides how long that one gets to exit.
pub(crate) fn converse<W: Write + Send, R: Read, T>(
    stdin: W,
    mut stdout: R,
    end: &impl End,
    stop: &Stop,
    write: impl FnOnce(&mut W) -> io::Result<()> + Send,
    read: impl FnOnce(&mut R) -> io::Result<T>,
) -> Result<T, Cut> {
    let (result, stopped) = thread::scope(|scope| {
        let (done, finished) = mpsc::channel::<()>();
        let woken = done.clone();
        let _waking = stop.cancel.waking(move || {
            woken.send(()).ok();
        });
        let watchdog = thread::Builder::new()
            .name("worker watchdog".into())
            .spawn_scoped(scope, move || {
                let left = stop.deadline.saturating_duration_since(Instant::now());
                let stopped = match finished.recv_timeout(left) {
                    Err(RecvTimeoutError::Timeout) => true,
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => stop.cancel.cancelled(),
                };
                if stopped {
                    end.end();
                }
                stopped
            });
        let Ok(watchdog) = watchdog else {
            return (Err(Cut::Unavailable), false);
        };
        let writer = thread::Builder::new()
            .name("worker writer".into())
            .spawn_scoped(scope, move || {
                let mut stdin = stdin;
                write(&mut stdin)
            });
        let result = match writer {
            Ok(writer) => {
                let reply = read(&mut stdout);
                if reply.is_err() {
                    end.end();
                }
                let sent = writer
                    .join()
                    .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()));
                match (reply, sent) {
                    (Ok(reply), Ok(())) => Ok(reply),
                    _ => Err(Cut::Lost),
                }
            }
            Err(_) => Err(Cut::Unavailable),
        };
        done.send(()).ok();
        (result, watchdog.join().unwrap_or(true))
    });
    if stopped { Err(Cut::Stopped) } else { result }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::{Cancel, Stop, Stopped};

    #[test]
    fn a_cancel_wakes_the_wait_set_before_it_and_one_set_after_it_at_once() {
        let cancel = Cancel::new();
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
        let cancel = Cancel::new();
        drop(cancel.waking(|| panic!("woken after its wait ended")));
        cancel.cancel();
    }

    #[test]
    fn a_stop_has_time_left_until_its_deadline_or_a_cancel() {
        let stop = Stop {
            deadline: Instant::now() + Duration::from_secs(30),
            cancel: Cancel::new(),
        };
        assert!(
            stop.left()
                .is_some_and(|left| left > Duration::from_secs(20))
        );
        assert_eq!(stop.stopped::<Stopped>(), Stopped::TimedOut);
        stop.cancel.cancel();
        assert_eq!(
            (stop.left(), stop.stopped::<Stopped>()),
            (None, Stopped::Cancelled)
        );
        let past = Stop {
            deadline: Instant::now(),
            cancel: Cancel::new(),
        };
        assert_eq!(
            (past.left(), past.stopped::<Stopped>()),
            (None, Stopped::TimedOut)
        );
    }
}
