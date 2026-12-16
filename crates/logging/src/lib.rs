//! Kumochi's file logger over admitted storage, for any process that holds that storage: a
//! bounded queue, one writer thread and `<prefix>.<date>.log` files, seven kept. A panic logs its
//! location only, written synchronously.
//!
//! Content (prompts, transcripts, screen text, images, tool arguments) is never logged, so nothing
//! needs redacting after the fact. Secrets are `kumochi_protocol::Secret`s and print as `***`.
//!
//! Only the Mac's admitted storage backs it today; Windows processes keep `tracing_appender` in
//! their own `logging` modules. Its tests run on every host.

#[cfg(target_os = "macos")]
mod platform;
#[cfg(any(test, target_os = "macos"))]
mod sink;

#[cfg(target_os = "macos")]
pub use platform::Logger;
#[cfg(any(test, target_os = "macos"))]
pub use sink::{Error, owner::StartError};
