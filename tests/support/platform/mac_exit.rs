//! Observe the exact exit of a test process even after its parent has gone.

use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::ptr;
use std::time::Instant;

pub(crate) struct ExitWitness {
    queue: OwnedFd,
    pid: libc::uintptr_t,
}

impl ExitWitness {
    pub(crate) fn arm(pid: u32) -> Self {
        // SAFETY: kqueue returns a new descriptor, not borrowed from another owner.
        let raw = unsafe { libc::kqueue() };
        assert!(raw >= 0, "create exit witness");
        // SAFETY: successful kqueue opened the descriptor and this struct alone owns it.
        let queue = unsafe { OwnedFd::from_raw_fd(raw) };
        let pid = libc::uintptr_t::try_from(pid).expect("pid fits an event identifier");
        let change = libc::kevent {
            ident: pid,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT | libc::NOTE_EXITSTATUS,
            data: 0,
            udata: ptr::null_mut(),
        };
        let now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: one valid change, no event output, and a zero timeout.
        let registered = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &raw const change,
                1,
                ptr::null_mut(),
                0,
                &raw const now,
            )
        };
        assert_eq!(registered, 0, "register exact fixture exit");
        Self { queue, pid }
    }

    pub(crate) fn status(&self, by: Instant) -> Option<libc::intptr_t> {
        let left = by.saturating_duration_since(Instant::now());
        let timeout = libc::timespec {
            tv_sec: libc::time_t::try_from(left.as_secs()).expect("bounded wait seconds"),
            tv_nsec: libc::c_long::from(left.subsec_nanos()),
        };
        let mut event = std::mem::MaybeUninit::<libc::kevent>::uninit();
        // SAFETY: the output slot is writable; the queue and timeout live through the call.
        let observed = unsafe {
            libc::kevent(
                self.queue.as_raw_fd(),
                ptr::null(),
                0,
                event.as_mut_ptr(),
                1,
                &raw const timeout,
            )
        };
        if observed != 1 {
            return None;
        }
        // SAFETY: a return of one means the output event was initialized.
        let event = unsafe { event.assume_init() };
        let exit = libc::NOTE_EXIT | libc::NOTE_EXITSTATUS;
        (event.ident == self.pid
            && event.filter == libc::EVFILT_PROC
            && event.flags & libc::EV_ERROR == 0
            && event.fflags & exit == exit)
            .then_some(event.data)
    }
}
