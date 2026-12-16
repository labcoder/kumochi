//! The OS file sinks behind the shared writer. Only the Mac has one today.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::Logger;
