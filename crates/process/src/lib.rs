//! Process starts the brain and the shell share. Every start that can inherit handles takes
//! [`spawn_lock`]; on Windows, a `Job` ends its processes with its last handle, and a
//! `Container` runs a child with no capabilities, and a `DumpExclusion` keeps a buffer out of the
//! process's crash dumps.

mod platform;

pub use platform::*;
