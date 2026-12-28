//! Reading a picked file for sealing: one checked handle, its length bounded before anything is
//! read, then exactly that many bytes and nothing more. The open and the reads run on their own
//! thread, so the deadline and a cancel bound them too.

use std::io::{ErrorKind, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use kumochi_attach_seal::worker::Fit;
use kumochi_attach_seal::{INPUT_CAP, Refusal};
use kumochi_process::ExcludedBytes;

use super::SealCancel;
use super::worker::seal_until;
use super::{Attachment, SealError, SealWorker, Unread};
use crate::platform::picked;
use crate::worker::Stop;

/// How much one read takes, so the deadline is checked between reads.
const CHUNK: usize = 64 * 1024;
/// How long a stopped reader's open or read is cancelled again, until the reader ends.
const RECANCEL: Duration = Duration::from_millis(50);
/// Set while a picked reader runs, so a reader the OS couldn't cancel isn't joined by another.
static READING: AtomicBool = AtomicBool::new(false);

/// Reads the file at `path`, as the user picked it, and seals it to `fit` in `worker`, ending at
/// `deadline` or at `cancel`: during the open, a read, the worker's start or the seal. Blocking,
/// so never on the UI thread. One file is read at a time across the process: a call while
/// another's reader still runs, even one that has stopped waiting for it, is `Busy` and reads
/// nothing.
///
/// # Errors
/// [`SealError`].
pub fn seal_file(
    worker: SealWorker<'_>,
    path: &Path,
    fit: Fit,
    deadline: Instant,
    cancel: &SealCancel,
) -> Result<Attachment, SealError> {
    if !crate::platform::picture_workers() {
        return Err(SealError::Unavailable);
    }
    let stop = Stop {
        deadline,
        cancel: cancel.clone(),
    };
    let input = load(path, &stop, crate::platform::picture_lock)?;
    seal_until(worker, fit, &input.0, &stop)
}

pub(super) fn load<L: Send + 'static>(
    path: &Path,
    stop: &Stop,
    acquire: impl FnOnce() -> std::io::Result<L> + Send + 'static,
) -> Result<(ExcludedBytes, L), SealError> {
    let path = path.to_owned();
    let reading = stop.clone();
    until(&READING, stop, move || {
        guarded(&reading, acquire, || {
            crate::platform::read_picked(&path, |file, len| read(file, len, &reading))
        })
    })
}

/// Keep the lock behind the bytes in drop order, even in an unanswered channel.
fn guarded<T, L>(
    stop: &Stop,
    acquire: impl FnOnce() -> std::io::Result<L>,
    intake: impl FnOnce() -> Result<T, SealError>,
) -> Result<(T, L), SealError> {
    let lock = acquire().map_err(|_| SealError::Unavailable)?;
    if stop.left().is_none() {
        return Err(stop.stopped());
    }
    Ok((intake()?, lock))
}

/// Runs `intake` on its own thread, unless `stop` has come by the time it starts, and waits for it
/// until `stop`. Then that thread's blocking open or read is cancelled and this returns why it
/// stopped without waiting for it: an open or read the OS can't cancel ends on its own, and what
/// it read is zeroed when it does. While `reading` shows a reader still running, this is `Busy`
/// and starts none.
fn until<T: Send + 'static>(
    reading: &'static AtomicBool,
    stop: &Stop,
    intake: impl FnOnce() -> Result<T, SealError> + Send + 'static,
) -> Result<T, SealError> {
    if reading.swap(true, Ordering::AcqRel) {
        return Err(SealError::Busy);
    }
    let (sent, got) = mpsc::sync_channel(2);
    let cancelled = sent.clone();
    let starting = stop.clone();
    let reader = thread::Builder::new()
        .name("picked reader".into())
        .spawn(move || {
            let read = {
                let _running = Running(reading);
                if starting.left().is_none() {
                    Err(starting.stopped())
                } else {
                    // The cancel's wake holds a sender too, so a panic must still answer.
                    catch_unwind(AssertUnwindSafe(intake)).unwrap_or(Err(SealError::Unavailable))
                }
            };
            // The guard has cleared, so a caller that gets this answer can start the next intake.
            drop(sent.send(read));
        })
        .map_err(|_| {
            reading.store(false, Ordering::Release);
            SealError::Unavailable
        })?;
    let _waking = stop
        .cancel
        .waking(move || drop(cancelled.try_send(Err(SealError::Cancelled))));
    match got.recv_timeout(stop.deadline.saturating_duration_since(Instant::now())) {
        Ok(Err(SealError::Cancelled)) => {
            cancel_reader(&reader, picked::cancel);
            Err(SealError::Cancelled)
        }
        Ok(read) => read,
        Err(RecvTimeoutError::Timeout) => {
            cancel_reader(&reader, picked::cancel);
            Err(SealError::TimedOut)
        }
        Err(RecvTimeoutError::Disconnected) => Err(SealError::Unavailable),
    }
}

/// Cancels `reader`'s blocking open or read with `cancel` every 10 ms until it ends, for at most
/// [`RECANCEL`]: a cancel finds nothing to cancel while the reader is between two calls, and the
/// next one would run to its own end.
fn cancel_reader<T>(reader: &thread::JoinHandle<T>, cancel: impl Fn(&thread::JoinHandle<T>)) {
    let until = Instant::now() + RECANCEL;
    loop {
        cancel(reader);
        if reader.is_finished() || Instant::now() >= until {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Clears its flag when its reader ends, by returning or by a panic.
struct Running(&'static AtomicBool);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Reads exactly `len` bytes from `from` until `stop`, then checks that nothing follows. A length
/// over the input cap, or none, is refused before anything is read or held. The bytes are kept
/// out of this process's crash dumps from before the first read, and wiped on every exit.
fn read(mut from: impl Read, len: u64, stop: &Stop) -> Result<ExcludedBytes, SealError> {
    let len = usize::try_from(len)
        .ok()
        .filter(|len| *len <= INPUT_CAP)
        .ok_or(Refusal::InputTooLarge)?;
    if len == 0 {
        return Err(Refusal::UnsupportedFormat.into());
    }
    let mut input = ExcludedBytes::zeroed(len).map_err(|_| SealError::Unavailable)?;
    let mut at = 0;
    while at < len {
        if stop.left().is_none() {
            return Err(stop.stopped());
        }
        let end = len.min(at + CHUNK);
        match from.read(&mut input[at..end]) {
            Ok(0) => return Err(SealError::Unreadable(Unread::Changed)),
            Ok(read) => at += read,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(picked::unread(&error)),
        }
    }
    loop {
        if stop.left().is_none() {
            return Err(stop.stopped());
        }
        return match from.read(&mut [0]) {
            Ok(0) => Ok(input),
            Ok(_) if len == INPUT_CAP => Err(Refusal::InputTooLarge.into()),
            Ok(_) => Err(SealError::Unreadable(Unread::Changed)),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => Err(picked::unread(&error)),
        };
    }
}

#[cfg(test)]
#[path = "intake_tests.rs"]
mod tests;
