#![expect(unsafe_code, reason = "reads the macOS continuous clock")]

use std::time::Duration;

use super::super::counter::{NANOS, age, left, stamp};

const CLOCK_MONOTONIC_RAW: std::ffi::c_uint = 4;

unsafe extern "C" {
    fn clock_gettime_nsec_np(clock_id: std::ffi::c_uint) -> u64;
}

pub(super) fn counter() -> Option<u64> {
    // SAFETY: This clock id is valid on Darwin; the call takes no pointers.
    let now = unsafe { clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) };
    read_sample(now)
}

fn read_sample(now: u64) -> Option<u64> {
    (now != 0).then_some(now)
}

/// Now on the same clock, for the drawing replay's receipt stamps.
#[cfg(draw_replay)]
pub(crate) fn qpc_now() -> Option<u64> {
    counter()
}

/// Age of a shell stamp on the continuous clock. Zero and future stamps are invalid.
pub(crate) fn qpc_age(t_qpc: u64) -> Option<Duration> {
    age(counter()?, NANOS, read_sample(t_qpc)?)
}

/// Stamp the budget in continuous nanoseconds. Parity with Windows is at admission,
/// not in the stamp's units: zero or elapsed budgets refuse, and an unrepresentable stamp is absent.
pub(crate) fn qpc_at(budget: Duration) -> Option<u64> {
    stamp(counter()?, NANOS, budget)
}

/// Read the remaining budget, or refuse a stamp at or before now.
pub(crate) fn qpc_left(deadline: u64) -> Option<Duration> {
    left(counter()?, NANOS, deadline)
}

#[cfg(test)]
mod tests;
