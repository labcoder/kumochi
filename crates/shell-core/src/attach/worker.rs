//! Sealing in a worker process: the shell sends the picked bytes to `kumochid --seal-worker`,
//! which decodes them where a codec's crash or runaway allocation can't reach the shell, and
//! reads back a sealed JPEG or a refusal. The worker is ended at the deadline or a cancel, or at
//! once when its reply is broken, and reaped before the call returns. Blocking, so never on the
//! UI thread.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use kumochi_attach_seal::worker::{Fit, read_reply, write_request};
use kumochi_attach_seal::{INPUT_CAP, Refusal, Sealed};
use kumochi_process::DumpExclusion;
use kumochi_protocol::constants::{SEAL_CONTAINER, SEAL_WORKER_ARG};

use super::cancel::{SealCancel, Stop};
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
    /// The seal was cancelled, and its reader or worker ended.
    #[error("sealing was cancelled")]
    Cancelled,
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

/// A sealed image the shell holds until Send: kept out of this process's crash dumps while held,
/// and zeroed when dropped.
pub struct Attachment {
    /// Declared first, so the registration ends before the JPEG is freed.
    #[cfg_attr(
        not(all(test, windows)),
        expect(dead_code, reason = "held for its drop, which ends the registration")
    )]
    dump: Option<DumpExclusion>,
    sealed: Sealed,
}

impl Attachment {
    fn new(sealed: Sealed) -> Self {
        // The reply's buffer was allocated at exactly the JPEG's length.
        let jpeg = sealed.jpeg();
        Self {
            dump: DumpExclusion::new(jpeg.as_ptr(), jpeg.len()),
            sealed,
        }
    }

    /// The sealed JPEG.
    #[must_use]
    pub fn jpeg(&self) -> &[u8] {
        self.sealed.jpeg()
    }

    /// The encoded width and height.
    #[must_use]
    pub fn size(&self) -> [u32; 2] {
        self.sealed.size()
    }
}

impl std::fmt::Debug for Attachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attachment")
            .field("bytes", &self.jpeg().len())
            .field("size", &self.size())
            .finish()
    }
}

/// Where a sealing worker runs: the brain's executable, in a container profile.
#[derive(Clone, Copy, Debug)]
pub struct SealWorker<'a> {
    exe: &'a Path,
    profile: &'a str,
}

impl<'a> SealWorker<'a> {
    /// The brain's `exe`, in the product's seal profile.
    #[must_use]
    pub fn new(exe: &'a Path) -> Self {
        Self {
            exe,
            profile: SEAL_CONTAINER,
        }
    }

    /// `exe` in the profile `profile`, so a test never starts one in the product's.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn in_profile(exe: &'a Path, profile: &'a str) -> Self {
        Self { exe, profile }
    }
}

/// Seals `input` to `fit` in a sealing worker, ending it at `deadline` or at `cancel`. Waits to
/// start it count toward the deadline too.
///
/// # Errors
/// [`SealError`].
pub fn seal_in_worker(
    worker: SealWorker<'_>,
    fit: Fit,
    input: &[u8],
    deadline: Instant,
    cancel: &SealCancel,
) -> Result<Attachment, SealError> {
    let stop = Stop {
        deadline,
        cancel: cancel.clone(),
    };
    seal_until(worker, fit, input, &stop)
}

/// Starts a real worker in `worker` and sends it nothing, so it waits on its first read until it's
/// ended: only the end at `deadline` or at `cancel` returns this call. Answers with the seal's
/// result and whether the worker was still running when it was first ended, so a worker that
/// exited by itself first can't pass for one the end stopped.
#[cfg(any(test, feature = "test-support"))]
pub fn seal_unsent(
    worker: SealWorker<'_>,
    deadline: Instant,
    cancel: &SealCancel,
) -> (Result<Attachment, SealError>, bool) {
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Ends its worker, first noting whether it was still running.
    struct Watched {
        inner: seal::Ender,
        ended: AtomicBool,
        running: AtomicBool,
    }

    impl End for Watched {
        fn end(&self) {
            if !self.ended.swap(true, Ordering::SeqCst) {
                let running = !self.inner.ended_within(Duration::ZERO);
                self.running.store(running, Ordering::SeqCst);
            }
            self.inner.end();
        }

        fn ended_within(&self, wait: Duration) -> bool {
            self.inner.ended_within(wait)
        }
    }

    let started = seal::start(worker.exe, SEAL_WORKER_ARG, worker.profile, &|| {
        Some(Duration::MAX)
    });
    let Ok(SealChild {
        stdin: _unsent,
        stdout,
        end,
    }) = started
    else {
        return (Err(SealError::Unavailable), false);
    };
    let watched = Watched {
        inner: end,
        ended: AtomicBool::new(false),
        running: AtomicBool::new(false),
    };
    let stop = Stop {
        deadline,
        cancel: cancel.clone(),
    };
    let sealed = exchange(io::sink(), stdout, &watched, Fit::Default, b"x", &stop);
    (sealed, watched.running.load(Ordering::SeqCst))
}

/// [`seal_in_worker`], until `stop`.
pub(super) fn seal_until(
    worker: SealWorker<'_>,
    fit: Fit,
    input: &[u8],
    stop: &Stop,
) -> Result<Attachment, SealError> {
    if input.len() > INPUT_CAP {
        return Err(Refusal::InputTooLarge.into());
    }
    if stop.left().is_none() {
        return Err(stop.stopped());
    }
    let started = seal::start(worker.exe, SEAL_WORKER_ARG, worker.profile, &|| stop.left());
    let SealChild { stdin, stdout, end } = started.map_err(|error| {
        if error.kind() == io::ErrorKind::Interrupted && stop.left().is_none() {
            return stop.stopped();
        }
        tracing::warn!(kind = ?error.kind(), "the sealing worker didn't start");
        SealError::Unavailable
    })?;
    exchange(stdin, stdout, &end, fit, input, stop)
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

/// Sends `input` on `stdin` and reads the reply on `stdout`, which must fit `fit`. A watchdog
/// ends the worker at `stop` and stays armed until both the read and the write are over; a
/// broken reply ends it at once. Then the worker gets [`REAP`] to exit before it is ended.
fn exchange(
    stdin: impl Write + Send,
    mut stdout: impl Read,
    end: &impl End,
    fit: Fit,
    input: &[u8],
    stop: &Stop,
) -> Result<Attachment, SealError> {
    let (result, stopped) = thread::scope(|scope| {
        let (done, finished) = mpsc::channel::<()>();
        let woken = done.clone();
        let _waking = stop.cancel.waking(move || {
            woken.send(()).ok();
        });
        let watchdog = thread::Builder::new()
            .name("seal watchdog".into())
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
                let reply = read_reply(&mut stdout, fit);
                if reply.is_err() {
                    end.end();
                }
                let wrote = writer
                    .join()
                    .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()));
                match (reply, wrote) {
                    (Ok(Ok(sealed)), Ok(())) => Ok(Attachment::new(sealed)),
                    (Ok(Err(refusal)), Ok(())) => Err(refusal.into()),
                    _ => Err(SealError::Lost),
                }
            }
            Err(_) => Err(SealError::Unavailable),
        };
        done.send(()).ok();
        (result, watchdog.join().unwrap_or(true))
    });
    let result = if stopped { Err(stop.stopped()) } else { result };
    if result.is_err() || !end.ended_within(REAP) {
        end.end();
    }
    result
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
