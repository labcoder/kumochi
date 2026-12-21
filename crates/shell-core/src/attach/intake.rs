//! Reading a picked file for sealing: one checked handle, its length bounded before anything is
//! read, then exactly that many bytes and nothing more. The deadline is checked between reads; the
//! open and a read in progress aren't bounded by it.

use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::Instant;

use kumochi_attach_seal::worker::Fit;
use kumochi_attach_seal::{INPUT_CAP, Refusal, Sealed};
use zeroize::Zeroizing;

use super::{SealError, seal_in_worker};
use crate::platform::picked;

/// How much one read takes, so the deadline is checked between reads.
const CHUNK: usize = 64 * 1024;

/// Reads the file at `path`, as the user picked it, and seals it to `fit` in a sealing worker
/// started from the brain's `exe`, ending at `deadline` between reads and during the seal.
/// Blocking, so never on the UI thread.
///
/// # Errors
/// [`SealError`].
pub fn seal_file(
    exe: &Path,
    path: &Path,
    fit: Fit,
    deadline: Instant,
) -> Result<Sealed, SealError> {
    let (file, len) = picked::open(path).map_err(|error| {
        tracing::warn!(kind = ?error.kind(), "a picked file wasn't opened");
        if error.kind() == ErrorKind::Unsupported {
            SealError::Unavailable
        } else {
            SealError::Unreadable
        }
    })?;
    let input = read(file, len, deadline)?;
    seal_in_worker(exe, fit, &input, deadline)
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
