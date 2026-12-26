//! The GPU voice worker's `AppContainer`, from kumochi-process; its tests stay with the brain,
//! whose test binary is the contained probe.

pub use kumochi_process::Container;

#[cfg(test)]
#[path = "container/tests.rs"]
mod tests;
