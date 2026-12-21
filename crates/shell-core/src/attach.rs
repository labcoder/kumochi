//! The attachment boundary: the shell seals a picked image only in the sealing worker, so a codec's
//! crash or runaway allocation ends that worker, never the shell. It re-exports what the worker's
//! reply carries and has no in-process seal.

pub use kumochi_attach_seal::worker::Fit;
pub use kumochi_attach_seal::{Refusal, Sealed};

mod worker;

pub use worker::{WorkerError, seal_in_worker};
