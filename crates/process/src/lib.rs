//! Process starts the brain and the shell share. Every start that can inherit handles takes
//! [`spawn_lock`]; on Windows, a `Job` ends its processes with its last handle, and a
//! `Container` runs a child with no capabilities.

mod platform;

pub use platform::*;
