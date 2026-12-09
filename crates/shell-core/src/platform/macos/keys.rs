//! The Mac's keyboard clock, which stamps the voice's readiness and a hold's queued presses.

unsafe extern "C" {
    /// libSystem's nanoseconds on `clock`, or 0 when it can't be read.
    fn clock_gettime_nsec_np(clock: libc::clockid_t) -> u64;
}

/// Nanoseconds since boot, not counting sleep: `CLOCK_UPTIME_RAW`, the clock `Instant` reads
/// here and a key event's mach timestamp scales to. 0 when it can't be read, which no readiness
/// check admits.
pub(crate) fn keyboard_ticks() -> u64 {
    // SAFETY: takes a clock id by value and touches no memory of ours.
    unsafe { clock_gettime_nsec_np(libc::CLOCK_UPTIME_RAW) }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
