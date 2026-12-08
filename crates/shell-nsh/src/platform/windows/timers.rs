//! The process's timer resolution. Windows wakes timers on its 15.6 ms tick unless a process asks for
//! finer, which would land a paced frame a refresh or more late, so the wait asks for 1 ms.

#[cfg(test)]
use std::cell::Cell;

use windows::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod, timeEndPeriod};

use crate::platform::Timers;

#[cfg(test)]
thread_local! {
    static HELD: Cell<usize> = const { Cell::new(0) };
}

/// The guards this thread holds now, for tests.
#[cfg(test)]
pub(crate) fn held() -> usize {
    HELD.get()
}

/// One 1 ms period while held, ended on drop; nothing when the system refused it.
pub(crate) struct Fine {
    begun: bool,
}

impl Drop for Fine {
    fn drop(&mut self) {
        #[cfg(test)]
        HELD.set(HELD.get() - 1);
        if self.begun {
            // SAFETY: plain call, ending the one period `fine` began.
            let ended = unsafe { timeEndPeriod(1) };
            debug_assert_eq!(ended, TIMERR_NOERROR, "a begun period ends");
        }
    }
}

impl Timers for super::Windows {
    type Fine = Fine;

    fn fine() -> Fine {
        // SAFETY: plain call; the guard ends the period it begins.
        let begun = unsafe { timeBeginPeriod(1) } == TIMERR_NOERROR;
        #[cfg(test)]
        HELD.set(HELD.get() + 1);
        Fine { begun }
    }
}
