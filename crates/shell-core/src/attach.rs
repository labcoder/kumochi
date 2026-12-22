//! The attachment boundary: the shell seals a picked image only in the sealing worker, so a codec's
//! crash or runaway allocation ends that worker, never the shell. It re-exports what the worker's
//! reply carries and has no in-process seal.

pub use kumochi_attach_seal::Refusal;
pub use kumochi_attach_seal::worker::Fit;

use std::path::Path;
use std::time::{Duration, Instant};

mod intake;
mod pending;
mod worker;

pub use crate::worker::Cancel as SealCancel;
pub use intake::seal_file;
pub(crate) use pending::turns_text;
pub use pending::{
    AttachId, Attachments, Blocked, Context, FileLabel, NoPick, Picked, Press, Recipient, Removed,
    SealAsk, Shown,
};
#[cfg(any(test, feature = "test-support"))]
pub use worker::seal_unsent;
pub use worker::{Attachment, SealError, SealWorker, Unread, seal_in_worker};

/// How long a picked file has to be read and sealed.
// shortcut: a guess, not a measured time; measure a slow disk and the largest admitted input on the
// reference machine before activation.
const SEAL_TIME: Duration = Duration::from_secs(15);

/// Reads and seals the file the user picked, in a worker of the installed brain. Blocking, so never
/// on the UI thread.
///
/// # Errors
/// [`SealError`].
pub fn seal_picked(path: &Path, ask: &SealAsk) -> Result<Attachment, SealError> {
    let deadline = Instant::now() + SEAL_TIME;
    let exe = std::env::current_exe()
        .and_then(|exe| crate::platform::brain_path(&exe))
        .map_err(|_| SealError::Unavailable)?;
    seal_file(SealWorker::new(&exe), path, ask.fit, deadline, &ask.cancel)
}

/// A sealed image for tests: three bytes of a worker's reply, 1 by 1.
///
/// # Panics
/// Never: the reply is whole.
#[cfg(any(test, feature = "test-support"))]
pub fn sealed_for_tests() -> Attachment {
    sealed_of(&[0xFF, 0xD8, 0xA7])
}

/// `jpeg` as a worker's 1×1 reply gives it, whatever its bytes are.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn sealed_of(jpeg: &[u8]) -> Attachment {
    let mut reply = vec![0, 1, 0, 0, 0, 1, 0, 0, 0];
    reply.extend(u32::try_from(jpeg.len()).expect("a length").to_le_bytes());
    reply.extend_from_slice(jpeg);
    kumochi_attach_seal::worker::read_reply_in(
        &mut reply.as_slice(),
        Fit::Default,
        worker::excluded,
    )
    .expect("a whole reply")
    .expect("a sealed one")
}
