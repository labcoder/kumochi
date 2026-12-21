//! Reading a picked file for sealing: one checked handle, its length bounded before anything is
//! read, then exactly that many bytes and nothing more. The open and the reads run on their own
//! thread, so the deadline bounds them too.

use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Instant;

use kumochi_attach_seal::worker::Fit;
use kumochi_attach_seal::{INPUT_CAP, Refusal, Sealed};
use zeroize::Zeroizing;

use super::{SealError, seal_in_worker};
use crate::platform::picked;

/// How much one read takes, so the deadline is checked between reads.
const CHUNK: usize = 64 * 1024;
/// Set while a picked reader runs, so a reader the OS couldn't cancel isn't joined by another.
static READING: AtomicBool = AtomicBool::new(false);

/// Reads the file at `path`, as the user picked it, and seals it to `fit` in a sealing worker
/// started from the brain's `exe`, ending at `deadline`: during the open, a read or the seal.
/// Blocking, so never on the UI thread. One file is read at a time across the process: a call
/// while another's reader still runs, even one that has timed out, is `Busy` and reads nothing.
///
/// # Errors
/// [`SealError`].
pub fn seal_file(
    exe: &Path,
    path: &Path,
    fit: Fit,
    deadline: Instant,
) -> Result<Sealed, SealError> {
    let path = path.to_owned();
    let input = until(&READING, deadline, move || {
        let (file, len) = picked::open(&path).map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "a picked file wasn't opened");
            if error.kind() == ErrorKind::Unsupported {
                SealError::Unavailable
            } else {
                SealError::Unreadable
            }
        })?;
        read(file, len, deadline)
    })?;
    seal_in_worker(exe, fit, &input, deadline)
}

/// Runs `intake` on its own thread, unless the deadline has passed by the time it starts, and
/// waits for it until `deadline`. Then that thread's blocking open or read is cancelled and this
/// returns `TimedOut` without waiting for it: an open or read the OS can't cancel ends on its own,
/// and what it read is zeroed when it does. While `reading` shows a reader still running, this is
/// `Busy` and starts none.
fn until(
    reading: &'static AtomicBool,
    deadline: Instant,
    intake: impl FnOnce() -> Result<Zeroizing<Vec<u8>>, SealError> + Send + 'static,
) -> Result<Zeroizing<Vec<u8>>, SealError> {
    if reading.swap(true, Ordering::AcqRel) {
        return Err(SealError::Busy);
    }
    let (sent, got) = mpsc::sync_channel(1);
    let reader = thread::Builder::new()
        .name("picked reader".into())
        .spawn(move || {
            let read = {
                let _running = Running(reading);
                if Instant::now() >= deadline {
                    Err(SealError::TimedOut)
                } else {
                    intake()
                }
            };
            // The guard has cleared, so a caller that gets this answer can start the next intake.
            drop(sent.send(read));
        })
        .map_err(|_| {
            reading.store(false, Ordering::Release);
            SealError::Unavailable
        })?;
    match got.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(read) => read,
        Err(RecvTimeoutError::Timeout) => {
            picked::cancel(&reader);
            Err(SealError::TimedOut)
        }
        Err(RecvTimeoutError::Disconnected) => Err(SealError::Unavailable),
    }
}

/// Clears its flag when its reader ends, by returning or by a panic.
struct Running(&'static AtomicBool);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Reads exactly `len` bytes from `from`, then checks that nothing follows. A length over the
/// input cap, or none, is refused before anything is read or held.
fn read(mut from: impl Read, len: u64, deadline: Instant) -> Result<Zeroizing<Vec<u8>>, SealError> {
    let len = usize::try_from(len)
        .ok()
        .filter(|len| *len <= INPUT_CAP)
        .ok_or(Refusal::InputTooLarge)?;
    if len == 0 {
        return Err(Refusal::UnsupportedFormat.into());
    }
    let mut input = Zeroizing::new(Vec::new());
    input
        .try_reserve_exact(len)
        .map_err(|_| SealError::Unavailable)?;
    input.resize(len, 0);
    let mut at = 0;
    while at < len {
        if Instant::now() >= deadline {
            return Err(SealError::TimedOut);
        }
        let end = len.min(at + CHUNK);
        match from.read(&mut input[at..end]) {
            Ok(0) => return Err(SealError::Unreadable),
            Ok(read) => at += read,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(SealError::Unreadable),
        }
    }
    loop {
        if Instant::now() >= deadline {
            return Err(SealError::TimedOut);
        }
        return match from.read(&mut [0]) {
            Ok(0) => Ok(input),
            Ok(_) if len == INPUT_CAP => Err(Refusal::InputTooLarge.into()),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            _ => Err(SealError::Unreadable),
        };
    }
}

#[cfg(test)]
#[path = "intake_tests.rs"]
mod tests;
