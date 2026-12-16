//! The performance counter: the clock the shell stamps its input with, and the one the brain
//! stamps a capture's deadline with for the screen worker.

use std::time::{Duration, Instant};

use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use super::super::counter::{age, hns, hns_up, left, stamp, ticks};

/// How long ago `t_qpc`, a performance-counter stamp taken on this machine, was taken. None when
/// the counter can't be read or the stamp is later than now.
pub(crate) fn qpc_age(t_qpc: u64) -> Option<Duration> {
    let (now, frequency) = counter()?;
    age(now, frequency, t_qpc)
}

/// The counter's stamp for `until`. The counter is read before the clock, so the stamp is never
/// later than `until`. None when the counter can't be read.
pub(crate) fn qpc_at(until: Instant) -> Option<u64> {
    let (now, frequency) = counter()?;
    stamp(
        now,
        frequency,
        until.saturating_duration_since(Instant::now()),
    )
}

/// How long until `stamp`, a stamp from [`qpc_at`] on this machine. None when the counter can't
/// be read or the stamp isn't later than now.
pub(crate) fn qpc_left(stamp: u64) -> Option<Duration> {
    let (now, frequency) = counter()?;
    left(now, frequency, stamp)
}

/// The counter now. None when it can't be read.
pub(crate) fn qpc_now() -> Option<u64> {
    counter().map(|(now, _)| now)
}

/// `span` in counter ticks, rounded up so a wait for it is never short. None when the counter
/// can't be read.
pub(crate) fn qpc_ticks(span: Duration) -> Option<u64> {
    let (_, frequency) = counter()?;
    ticks(span, frequency)
}

/// A counter stamp in the 100-ns units Windows gives a captured frame's draw time in. None when
/// the counter can't be read.
pub(crate) fn qpc_hns(stamp: u64) -> Option<u64> {
    let (_, frequency) = counter()?;
    hns(stamp, frequency)
}

/// [`qpc_hns`] rounded up, for a draw time a frame must reach.
pub(crate) fn qpc_hns_up(stamp: u64) -> Option<u64> {
    let (_, frequency) = counter()?;
    hns_up(stamp, frequency)
}

fn counter() -> Option<(u64, u64)> {
    let (mut now, mut frequency) = (0_i64, 0_i64);
    // SAFETY: `now` is writable for the call.
    if unsafe { QueryPerformanceCounter(&raw mut now) } == 0 {
        return None;
    }
    // SAFETY: `frequency` is writable for the call.
    if unsafe { QueryPerformanceFrequency(&raw mut frequency) } == 0 {
        return None;
    }
    Some((
        u64::try_from(now).ok()?,
        u64::try_from(frequency)
            .ok()
            .filter(|&frequency| frequency > 0)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_counter_ages_a_stamp_of_now_and_refuses_a_later_one() {
        let now = qpc_now().expect("the counter reads");
        let age = qpc_age(now).expect("a stamp of now is not later than now");
        assert!(age < Duration::from_secs(1), "{age:?}");
        assert_eq!(qpc_age(u64::MAX), None);
    }
}
