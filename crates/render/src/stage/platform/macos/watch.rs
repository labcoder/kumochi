//! A device's marker command buffers and their wake: what tells the stage thread, asleep, that
//! Metal finished what the queue was handed or failed it, and which of the two
//! (docs/development/render.md).

use std::{
    ptr::{self, NonNull},
    sync::{
        Arc, OnceLock,
        atomic::{self, AtomicBool, AtomicU64, Ordering},
    },
};

use block2::RcBlock;
use dispatch2::{DispatchRetained, DispatchSemaphore};
use objc2::{
    Message as _,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_metal::{MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandQueue};

#[cfg(test)]
pub(super) mod tests;

/// The block Metal runs when a marker completes.
type Handler = RcBlock<dyn Fn(NonNull<ProtocolObject<dyn MTLCommandBuffer>>)>;

/// What the markers' completions write, from whichever thread Metal runs the handler on.
struct Completions {
    /// Markers completed, with an error or not. It only rises.
    completed: AtomicU64,
    /// Set for good once a marker completed with an error.
    errored: AtomicBool,
    /// The stage thread's semaphore, once its wait has taken the watch.
    wake: OnceLock<DispatchRetained<DispatchSemaphore>>,
    /// The next completion counts as an error, as a removal's would.
    #[cfg(test)]
    fail: AtomicBool,
}

impl Completions {
    /// Counts one marker completed with `status`, latching anything but `Completed` as an error
    /// before the count shows it, then wakes the stage thread once its wait has taken the watch.
    fn complete(&self, status: MTLCommandBufferStatus) {
        let failed = status != MTLCommandBufferStatus::Completed;
        #[cfg(test)]
        let failed = failed | self.fail.swap(false, Ordering::AcqRel);
        if failed {
            self.errored.store(true, Ordering::Release);
        }
        self.completed.fetch_add(1, Ordering::AcqRel);
        // Paired with `Watch::wake`'s: one side sees the other, so no completion goes unseen.
        atomic::fence(Ordering::SeqCst);
        if let Some(wake) = self.wake.get() {
            wake.signal();
        }
    }
}

/// One Metal device's queue, the completion handler every marker runs, made once, and the count
/// of markers committed. It is dropped with its device, or forgotten with a retained one.
pub(crate) struct Watch {
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    handler: Handler,
    completions: Arc<Completions>,
    committed: u64,
    /// Completions the wait has answered for.
    seen: AtomicU64,
    /// The queue gives no command buffer, as it may when it has none left.
    #[cfg(test)]
    refusing: AtomicBool,
}

// SAFETY: `RcBlock` isn't `Send` only because a block may capture anything. This one is shared
// only with Metal, which may call it on any thread, and its closure is `Send` and `Sync` (checked
// where it is made). So `Gpu` stays `Send` on the Mac, as Windows' is.
unsafe impl Send for Watch {}

/// Compiles only for a value any thread may own and share.
fn shareable<T: Send + Sync>(_: &T) {}

impl Watch {
    /// A watch on `queue`, the device's one queue. None when the queue isn't Metal's.
    pub(crate) fn new(_: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        // SAFETY: the hal queue is only read for its raw queue, which the watch retains; wgpu
        // keeps owning both.
        let hal = unsafe { queue.as_hal::<wgpu::hal::api::Metal>() }?;
        let queue = hal.as_raw().retain();
        drop(hal);
        let completions = Arc::new(Completions {
            completed: AtomicU64::new(0),
            errored: AtomicBool::new(false),
            wake: OnceLock::new(),
            #[cfg(test)]
            fail: AtomicBool::new(false),
        });
        let done = Arc::clone(&completions);
        let complete = move |buffer: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
            // SAFETY: Metal passes the command buffer that completed, live for the call.
            done.complete(unsafe { buffer.as_ref() }.status());
        };
        shareable(&complete);
        let handler = RcBlock::new(complete);
        Some(Self {
            queue,
            handler,
            completions,
            committed: 0,
            seen: AtomicU64::new(0),
            #[cfg(test)]
            refusing: AtomicBool::new(false),
        })
    }

    /// Commits the next marker, an empty command buffer, behind everything the queue was handed:
    /// one queue's command buffers run in the order committed. Whether it took: when the queue
    /// gives no command buffer, no marker is counted and the work stays handed.
    pub(crate) fn mark(&mut self) -> bool {
        autoreleasepool(|_| {
            let buffer = self.queue.commandBuffer();
            #[cfg(test)]
            let buffer = buffer.filter(|_| !self.refusing.load(Ordering::Acquire));
            let Some(buffer) = buffer else {
                return false;
            };
            // SAFETY: the handler is a live heap block, which Metal copies for the buffer.
            unsafe { buffer.addCompletedHandler(RcBlock::as_ptr(&self.handler)) };
            buffer.commit();
            self.committed += 1;
            true
        })
    }

    /// Whether every marker committed has completed, or none once one completed with an error.
    /// The error is final, so no later completion undoes it; and counts only rise, so a
    /// completion read before a newer marker can't stand for it.
    pub(crate) fn reached(&self) -> Option<bool> {
        let completed = self.completions.completed.load(Ordering::Acquire);
        (!self.completions.errored.load(Ordering::Acquire)).then_some(completed == self.committed)
    }

    /// Keeps the queue reference and the handler for the process, with a retained device.
    pub(crate) fn retain(self) {
        std::mem::forget(self);
    }

    /// Makes `semaphore`, the stage thread's, the one every marker signals from then on. A stage
    /// waits with one signal for its life.
    pub(super) fn wake(&self, semaphore: &DispatchRetained<DispatchSemaphore>) {
        let held = self.completions.wake.get_or_init(|| semaphore.clone());
        debug_assert!(
            ptr::eq::<DispatchSemaphore>(&raw const **held, &raw const **semaphore),
            "one stage thread waits on a watch"
        );
        atomic::fence(Ordering::SeqCst);
    }

    /// Whether a marker completed since the wait last asked, including one before the wait took
    /// the watch.
    pub(super) fn news(&self) -> bool {
        let completed = self.completions.completed.load(Ordering::Acquire);
        self.seen.swap(completed, Ordering::AcqRel) != completed
    }
}

/// A hold on a device's queue that only [`Gate::open`] or its drop lifts, so a test decides when
/// the queue reaches a marker.
#[cfg(test)]
pub(crate) struct Gate(Retained<ProtocolObject<dyn objc2_metal::MTLSharedEvent>>);

#[cfg(test)]
impl Watch {
    /// Makes the queue wait, ahead of everything it is handed from now on, for the gate.
    pub(crate) fn hold(&self) -> Gate {
        use objc2_metal::{MTLDevice as _, MTLEvent};
        let event = self
            .queue
            .device()
            .newSharedEvent()
            .expect("a shared event");
        autoreleasepool(|_| {
            let buffer = self.queue.commandBuffer().expect("a command buffer");
            buffer.encodeWaitForEvent_value(ProtocolObject::<dyn MTLEvent>::from_ref(&*event), 1);
            buffer.commit();
        });
        Gate(event)
    }

    /// Makes the next marker to complete count as failed, as a removed device's does: Metal
    /// can't remove a GPU on demand.
    pub(crate) fn fail_next(&self) {
        self.completions.fail.store(true, Ordering::Release);
    }

    /// Makes the queue give no command buffer until [`Watch::relent`].
    pub(crate) fn refuse(&self) {
        self.refusing.store(true, Ordering::Release);
    }

    /// Makes the queue give command buffers again.
    pub(crate) fn relent(&self) {
        self.refusing.store(false, Ordering::Release);
    }
}

#[cfg(test)]
impl Gate {
    /// Lets the queue run what it was handed since the hold.
    pub(crate) fn open(self) {
        drop(self);
    }
}

#[cfg(test)]
impl Drop for Gate {
    fn drop(&mut self) {
        use objc2_metal::MTLSharedEvent as _;
        self.0.setSignaledValue(1);
    }
}
