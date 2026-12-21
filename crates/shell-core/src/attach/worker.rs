//! Sealing in a worker process: the shell sends the picked bytes to `kumochid --seal-worker`,
//! which decodes them where a codec's crash or runaway allocation can't reach the shell, and
//! reads back a sealed JPEG or a refusal. The worker is ended at the deadline and reaped before
//! the call returns. Blocking, so never on the UI thread.

use std::io;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use kumochi_attach_seal::worker::{Fit, read_reply, write_request};
use kumochi_attach_seal::{Refusal, Sealed};
use kumochi_protocol::constants::{SEAL_CONTAINER, SEAL_WORKER_ARG};

use crate::platform::{SealChild, seal};

/// How long a worker that replied gets to exit before its job ends it.
const REAP: Duration = Duration::from_secs(2);

/// Why sealing in the worker gave no image. It carries no path or image byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WorkerError {
    /// This system can't start a contained worker, or the start failed.
    #[error("the sealing worker couldn't start")]
    Unavailable,
    /// The worker refused the image.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The worker ended without a whole reply: it crashed, ran out of memory or broke the
    /// exchange.
    #[error("the sealing worker ended without a reply")]
    Lost,
    /// The deadline passed first, and the worker was ended.
    #[error("the sealing worker ran out of time")]
    TimedOut,
}

/// Seals `input` to `fit` in a sealing worker started from the brain's `exe`, ending it at
/// `deadline`.
///
/// # Errors
/// [`WorkerError`].
pub fn seal_in_worker(
    exe: &Path,
    fit: Fit,
    input: &[u8],
    deadline: Instant,
) -> Result<Sealed, WorkerError> {
    let child =
        seal::start(exe, SEAL_WORKER_ARG, SEAL_CONTAINER).map_err(|_| WorkerError::Unavailable)?;
    exchange(child, fit, input, deadline)
}

/// Sends `input` to the started `child` and reads its reply, ending it at `deadline`; then waits
/// for it to exit, ending it if it doesn't.
fn exchange(
    child: SealChild,
    fit: Fit,
    input: &[u8],
    deadline: Instant,
) -> Result<Sealed, WorkerError> {
    let SealChild {
        stdin,
        mut stdout,
        end,
    } = child;
    let (reply, wrote, timed_out) = thread::scope(|scope| {
        let (done, finished) = mpsc::channel::<()>();
        let end = &end;
        let watchdog = scope.spawn(move || {
            let left = deadline.saturating_duration_since(Instant::now());
            let expired = finished.recv_timeout(left) == Err(RecvTimeoutError::Timeout);
            if expired {
                end.end();
            }
            expired
        });
        let writer = scope.spawn(move || {
            let mut stdin = stdin;
            write_request(&mut stdin, fit, input)
        });
        let reply = read_reply(&mut stdout);
        drop(done);
        let wrote = writer
            .join()
            .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()));
        (reply, wrote, watchdog.join().unwrap_or(true))
    });
    if !end.ended_within(REAP) {
        end.end();
    }
    if timed_out {
        return Err(WorkerError::TimedOut);
    }
    match (reply, wrote) {
        (Ok(Ok(sealed)), Ok(())) => Ok(sealed),
        (Ok(Err(refusal)), Ok(())) => Err(refusal.into()),
        _ => Err(WorkerError::Lost),
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
