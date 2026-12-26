//! Every start that can inherit handles takes [`spawn_lock`]. On Mac, `SigningInfo` reads
//! signing fields without deciding which code to trust. On Windows, a `Job` ends its processes
//! with its last handle, a `Container` runs a child with no capabilities, and a `DumpExclusion`
//! keeps a buffer out of crash dumps. [`ExcludedBytes`] wipes it before the exclusion ends.

mod excluded;
mod platform;

pub use excluded::ExcludedBytes;
pub use platform::*;
