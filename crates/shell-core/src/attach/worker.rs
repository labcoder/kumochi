//! Sealing in a worker process: the shell sends the picked bytes to `kumochid --seal-worker`,
//! which decodes them where a codec's crash or runaway allocation can't reach the shell, and
//! reads back a sealed JPEG or a refusal. The worker is ended at the deadline, or at once when
//! its reply is broken, and reaped before the call returns. Blocking, so never on the UI thread.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use kumochi_attach_seal::worker::{Fit, read_reply, write_request};
use kumochi_attach_seal::{INPUT_CAP, Refusal, Sealed};
use kumochi_protocol::constants::{SEAL_CONTAINER, SEAL_WORKER_ARG};

use crate::platform::{SealChild, seal};

/// How long a worker that replied gets to exit before its job ends it.
const REAP: Duration = Duration::from_secs(2);

/// Why sealing gave no image. It carries no path or image byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    /// This system can't start a contained worker, or the start failed.
    #[error("the sealing worker couldn't start")]
    Unavailable,
    /// The picked file wasn't read, for the reason it carries.
    #[error("the picked file couldn't be read")]
    Unreadable(Unread),
    /// The image was refused, by the worker or, over the input cap, before one started.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The worker ended without a whole reply: it crashed, ran out of memory or broke the
    /// exchange.
    #[error("the sealing worker ended without a reply")]
    Lost,
    /// The deadline passed first, and the worker was ended.
    #[error("the sealing worker ran out of time")]
    TimedOut,
    /// Another picked file is still being read, perhaps by a reader the OS couldn't cancel; one
    /// is read at a time.
    #[error("another picked file is still being read")]
    Busy,
}

/// Why a picked file wasn't read, so the user can be told what would help. It carries no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// It isn't there.
    Missing,
    /// Its content isn't on this device: a cloud placeholder, an offline file, or a file on a
    /// network share or mapped drive.
    NotHere,
    /// It isn't a regular file: a folder, a link or a device.
    NotAFile,
    /// Another app has it open for writing.
    InUse,
    /// This user can't read it.
    Denied,
    /// It changed length while it was read.
    Changed,
    /// Opening or reading it failed for another reason.
    Failed,
}

/// Seals `input` to `fit` in a sealing worker started from the brain's `exe`, ending it at
/// `deadline`.
///
/// # Errors
/// [`SealError`].
pub fn seal_in_worker(
    exe: &Path,
    fit: Fit,
    input: &[u8],
    deadline: Instant,
) -> Result<Sealed, SealError> {
    if input.len() > INPUT_CAP {
        return Err(Refusal::InputTooLarge.into());
    }
    let SealChild { stdin, stdout, end } = seal::start(exe, SEAL_WORKER_ARG, SEAL_CONTAINER)
        .map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "the sealing worker didn't start");
            SealError::Unavailable
        })?;
    exchange(stdin, stdout, &end, fit, input, deadline)
}

/// What ends a started worker, and whether it has exited.
trait End: Sync {
    /// Ends the worker now, which closes its ends of the pipes.
    fn end(&self);
    /// Whether the worker exited within `wait`.
    fn ended_within(&self, wait: Duration) -> bool;
}

impl End for seal::Ender {
    fn end(&self) {
        seal::Ender::end(self);
    }

    fn ended_within(&self, wait: Duration) -> bool {
        seal::Ender::ended_within(self, wait)
    }
}

/// Sends `input` on `stdin` and reads the reply on `stdout`. A watchdog ends the worker at
/// `deadline` and stays armed until both the read and the write are over; a broken reply ends it
/// at once. Then the worker gets [`REAP`] to exit before it is ended.
fn exchange(
    stdin: impl Write + Send,
    mut stdout: impl Read,
    end: &impl End,
    fit: Fit,
    input: &[u8],
    deadline: Instant,
) -> Result<Sealed, SealError> {
    let (result, timed_out) = thread::scope(|scope| {
        let (done, finished) = mpsc::channel::<()>();
        let watchdog = thread::Builder::new()
            .name("seal watchdog".into())
            .spawn_scoped(scope, move || {
                let left = deadline.saturating_duration_since(Instant::now());
                let expired = finished.recv_timeout(left) == Err(RecvTimeoutError::Timeout);
                if expired {
                    end.end();
                }
                expired
            });
        let Ok(watchdog) = watchdog else {
            return (Err(SealError::Unavailable), false);
        };
        let writer = thread::Builder::new()
            .name("seal writer".into())
            .spawn_scoped(scope, move || {
                let mut stdin = stdin;
                write_request(&mut stdin, fit, input)
            });
        let result = match writer {
            Ok(writer) => {
                let reply = read_reply(&mut stdout);
                if reply.is_err() {
                    end.end();
                }
                let wrote = writer
                    .join()
                    .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()));
                match (reply, wrote) {
                    (Ok(Ok(sealed)), Ok(())) => Ok(sealed),
                    (Ok(Err(refusal)), Ok(())) => Err(refusal.into()),
                    _ => Err(SealError::Lost),
                }
            }
            Err(_) => Err(SealError::Unavailable),
        };
        drop(done);
        (result, watchdog.join().unwrap_or(true))
    });
    let result = if timed_out {
        Err(SealError::TimedOut)
    } else {
        result
    };
    if result.is_err() || !end.ended_within(REAP) {
        end.end();
    }
    result
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
