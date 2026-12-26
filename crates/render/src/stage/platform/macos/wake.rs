//! The stage thread's one wake on the Mac: a dispatch semaphore that the signal, the timer's due,
//! the device watch's markers and main's notes on the host all reach, with no lock or allocation
//! per wake (docs/development/render.md).

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use dispatch2::{DispatchRetained, DispatchSemaphore, DispatchTime};

use super::{Watch, window};
use crate::stage::platform::Woke;

#[cfg(test)]
mod tests;

/// The stage thread's wake: the semaphore every waker signals, and whether the signal itself was
/// raised since the wait last answered it.
pub(crate) struct Signal {
    semaphore: DispatchRetained<DispatchSemaphore>,
    raised: AtomicBool,
}

impl Signal {
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Windows' signature, where the system can refuse"
    )]
    /// A new wake, lowered.
    pub(crate) fn new() -> Option<Self> {
        Some(Self {
            semaphore: DispatchSemaphore::new(0),
            raised: AtomicBool::new(false),
        })
    }

    /// Raises the signal and wakes the wait; raises before the wait answers count once.
    pub(crate) fn raise(&self) {
        if !self.raised.swap(true, Ordering::AcqRel) {
            self.semaphore.signal();
        }
    }
}

/// The one due the wait sleeps until.
pub(crate) struct Timer {
    due: Option<Instant>,
}

impl Timer {
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Windows' signature, where the system can refuse"
    )]
    /// A timer with nothing due.
    pub(crate) fn new() -> Option<Self> {
        Some(Self { due: None })
    }

    /// Keeps `due` for the wait, or none.
    pub(crate) fn arm(&mut self, due: Option<Instant>, _: Instant) {
        self.due = due;
    }
}

/// Sleeps until the device `watch` watches completes a marker, failed or not, the signal is
/// raised, main notes occlusion, a screen change or retirement proof, or the due passes; a timer
/// wake forgets the due. Each signals the one semaphore, and a count left by a wake already
/// answered only sleeps again. A note answers as the signal does, since the turn after any wake
/// reads the host again. Never none: the wait can't fail.
pub(crate) fn wait(signal: &Signal, timer: &mut Timer, watch: Option<&Watch>) -> Option<Woke> {
    if let Some(watch) = watch {
        watch.wake(&signal.semaphore);
    }
    window::wake(&signal.semaphore);
    loop {
        if watch.is_some_and(Watch::news) {
            return Some(Woke::Device);
        }
        if window::news() || signal.raised.swap(false, Ordering::AcqRel) {
            return Some(Woke::Signal);
        }
        let until = match timer.due {
            None => DispatchTime::FOREVER,
            Some(due) => {
                let left = due.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    timer.due = None;
                    return Some(Woke::Timer);
                }
                DispatchTime::try_from(left).unwrap_or(DispatchTime::FOREVER)
            }
        };
        // A timeout is read from the clock above, on the next pass.
        signal.semaphore.wait(until);
    }
}
