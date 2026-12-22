//! The attachment boundary: the shell seals a picked image only in the sealing worker, so a codec's
//! crash or runaway allocation ends that worker, never the shell. It re-exports what the worker's
//! reply carries and has no in-process seal.

pub use kumochi_attach_seal::Refusal;
pub use kumochi_attach_seal::worker::Fit;

mod intake;
mod worker;

pub use crate::worker::Cancel as SealCancel;
pub use intake::seal_file;
#[cfg(any(test, feature = "test-support"))]
pub use worker::seal_unsent;
pub use worker::{Attachment, SealError, SealWorker, Unread, seal_in_worker};
