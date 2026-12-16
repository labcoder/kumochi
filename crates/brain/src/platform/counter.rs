//! Monotonic counter arithmetic every backend shares. Only reading the counter is native: Windows
//! reads the performance counter at its own frequency, macOS a nanosecond clock at 10^9.

use std::time::Duration;

/// macOS's continuous clock counts nanoseconds.
#[cfg_attr(
    not(any(target_os = "macos", test)),
    expect(dead_code, reason = "only the Mac counter counts nanoseconds")
)]
pub(super) const NANOS: u64 = 1_000_000_000;

/// How long ago `t_qpc` was taken, or None when it's later than `now`.
#[cfg_attr(
    not(any(windows, test)),
    expect(
        dead_code,
        reason = "only Windows stamps input on a clock the brain reads"
    )
)]
pub(super) fn age(now: u64, frequency: u64, t_qpc: u64) -> Option<Duration> {
    Some(span(now.checked_sub(t_qpc)?, frequency))
}

/// How long until `stamp`, or None when it isn't later than `now`.
pub(super) fn left(now: u64, frequency: u64, stamp: u64) -> Option<Duration> {
    let ticks = stamp.checked_sub(now).filter(|&ticks| ticks > 0)?;
    Some(span(ticks, frequency))
}

/// Rounds down, so a deadline's stamp is never later than the deadline.
pub(super) fn stamp(now: u64, frequency: u64, after: Duration) -> Option<u64> {
    let ticks = after.as_nanos() * u128::from(frequency) / 1_000_000_000;
    now.checked_add(u64::try_from(ticks).ok()?)
}

#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only Windows waits in counter ticks")
)]
pub(super) fn ticks(span: Duration, frequency: u64) -> Option<u64> {
    let nanos = span.as_nanos().checked_mul(u128::from(frequency))?;
    u64::try_from(nanos.div_ceil(1_000_000_000)).ok()
}

/// Rounds down, as Windows does for a frame's draw time.
#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only Windows frames carry 100-ns draw times")
)]
pub(super) fn hns(stamp: u64, frequency: u64) -> Option<u64> {
    u64::try_from(u128::from(stamp) * 10_000_000 / u128::from(frequency)).ok()
}

#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only Windows frames carry 100-ns draw times")
)]
pub(super) fn hns_up(stamp: u64, frequency: u64) -> Option<u64> {
    u64::try_from((u128::from(stamp) * 10_000_000).div_ceil(u128::from(frequency))).ok()
}

/// Rounds down, so time left is never overstated.
fn span(ticks: u64, frequency: u64) -> Duration {
    let nanos = u128::from(ticks) * 1_000_000_000 / u128::from(frequency);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests;
