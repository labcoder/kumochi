//! The attachment boundary: the shell seals a picked image only in the sealing worker, so a codec's
//! crash or runaway allocation ends that worker, never the shell. It re-exports what the worker's
//! reply carries and has no in-process seal.

pub use kumochi_attach_seal::worker::Fit;
pub use kumochi_attach_seal::{Refusal, Sealed};

mod cancel;
mod intake;
mod pending;
mod worker;

pub use cancel::SealCancel;
pub use intake::seal_file;
pub use pending::{
    AttachId, Attachments, Blocked, Context, FileLabel, Picked, Press, Recipient, Removed, Shown,
};
#[cfg(any(test, feature = "test-support"))]
pub use worker::seal_unsent;
pub use worker::{SealError, SealWorker, Unread, seal_in_worker};

/// A sealed image for tests: three bytes of a worker's reply, 1 by 1.
///
/// # Panics
/// Never: the reply is whole.
#[cfg(any(test, feature = "test-support"))]
pub fn sealed_for_tests() -> Sealed {
    let reply = [0, 1, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 0xFF, 0xD8, 0xA7];
    read_for_tests(&reply)
}

#[cfg(test)]
fn sealed_of_len_for_tests(len: usize) -> Sealed {
    let mut reply = vec![0, 1, 0, 0, 0, 1, 0, 0, 0];
    reply.extend(u32::try_from(len).expect("a length").to_le_bytes());
    reply.resize(reply.len() + len, 0);
    read_for_tests(&reply)
}

#[cfg(any(test, feature = "test-support"))]
fn read_for_tests(mut reply: &[u8]) -> Sealed {
    kumochi_attach_seal::worker::read_reply(&mut reply, Fit::Default)
        .expect("a whole reply")
        .expect("a sealed one")
}
