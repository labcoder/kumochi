//! Sealing in a worker process: the shell sends the picked bytes to the picture worker,
//! which decodes them where a codec's crash or runaway allocation can't reach the shell, and
//! reads back a sealed JPEG or a refusal. A deadline, cancel or broken reply requests an end;
//! on Mac the owner may still be reaping after a failure returns. Never call on the UI thread.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use kumochi_attach_seal::worker::{Fit, read_reply_in, write_request};
use kumochi_attach_seal::{INPUT_CAP, Refusal, Sealed};
use kumochi_process::ExcludedBytes;
use kumochi_protocol::constants::{SEAL_CONTAINER, SEAL_WORKER_ARG};

use super::SealCancel;
use crate::platform::{ContainedChild, ContainedWorker, contained};
use crate::worker::{Cut, End, Stop, Stopped, converse};

/// How long a worker that replied gets to exit before its job ends it.
const REAP: Duration = Duration::from_secs(2);
/// What the worker's job may commit in all.
// shortcut: a bound above the decoder's 160 MiB and the 25 MiB input. The largest inputs our tests
// can make peaked at 187 MiB on the reference machine; one that needs more ends only its worker.
const WORKER_MEMORY: usize = 512 * 1024 * 1024;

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

impl From<Stopped> for SealError {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::TimedOut => Self::TimedOut,
            Stopped::Cancelled => Self::Cancelled,
        }
    }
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
    /// A picked image has another hard link or a symbolic link in its path.
    Linked,
    /// Another app has it open for writing.
    InUse,
    /// This user can't read it.
    Denied,
    /// It changed while it was read.
    Changed,
    /// Opening or reading it failed for another reason.
    Failed,
}

/// A sealed image the shell holds until Send: kept out of this process's crash dumps from before
/// its first byte arrives, and wiped before that ends.
pub type Attachment = Sealed<ExcludedBytes>;

/// The reply's JPEG buffer: `len` zero bytes, excluded from crash dumps before any is read.
pub(super) fn excluded(len: usize) -> io::Result<ExcludedBytes> {
    ExcludedBytes::zeroed(len).map_err(|_| io::ErrorKind::OutOfMemory.into())
}

/// The sealing executable and its Windows container profile.
#[derive(Clone, Copy, Debug)]
pub struct SealWorker<'a> {
    exe: &'a Path,
    profile: &'a str,
}

impl<'a> SealWorker<'a> {
    /// The brain executable on Windows, the nested picture helper on Mac.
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

    fn contained(self) -> ContainedWorker<'a> {
        ContainedWorker {
            exe: self.exe,
            arg: SEAL_WORKER_ARG,
            profile: self.profile,
            memory: WORKER_MEMORY,
        }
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
        inner: contained::Ender,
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

    let started = contained::start(&worker.contained(), &|| Some(Duration::MAX));
    let Ok(ContainedChild {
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
    let started = contained::start(&worker.contained(), &|| stop.left());
    let ContainedChild { stdin, stdout, end } = started.map_err(|error| {
        if error.kind() == io::ErrorKind::Interrupted && stop.left().is_none() {
            return stop.stopped();
        }
        tracing::warn!(kind = ?error.kind(), "the sealing worker didn't start");
        SealError::Unavailable
    })?;
    exchange(stdin, stdout, &end, fit, input, stop)
}

/// Sends `input` on `stdin` and reads the reply on `stdout`, which must fit `fit`, until `stop`
/// ([`converse`]). Then the worker gets [`REAP`] to exit before it is ended.
fn exchange(
    stdin: impl Write + Send,
    stdout: impl Read,
    end: &impl End,
    fit: Fit,
    input: &[u8],
    stop: &Stop,
) -> Result<Attachment, SealError> {
    let reply = converse(
        stdin,
        stdout,
        end,
        stop,
        |stdin| write_request(stdin, fit, input),
        |stdout| read_reply_in(stdout, fit, excluded),
    );
    let result = match reply {
        Ok(reply) => reply.map_err(SealError::from),
        Err(Cut::Unavailable) => Err(SealError::Unavailable),
        Err(Cut::Lost) => Err(SealError::Lost),
        Err(Cut::Stopped) => Err(stop.stopped()),
    };
    if result.is_err() {
        end.end();
    } else if !end.accept_seal(stop, REAP) {
        end.end();
        return Err(if stop.left().is_none() {
            stop.stopped()
        } else {
            SealError::Lost
        });
    }
    result
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
