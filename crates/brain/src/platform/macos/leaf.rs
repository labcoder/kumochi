//! A macOS leaf worker ends with the brain that started it. Darwin has no Job Object to end it,
//! so the worker watches its parent itself: armed before it serves, and `_exit` on any loss.

use std::thread;

use tokio::runtime;
use tokio::sync::watch;

use super::parent::ParentWatch;
use crate::platform::shell_process::{Unconfirmed, Verdict};

/// A worker whose brain is gone, or can no longer be confirmed, exits with `EX_SOFTWARE`.
const ORPHANED: libc::c_int = 70;

/// Holds the brain's watch for the worker's lifetime. Dropping it closes the watch, which ends
/// the worker like a loss.
#[must_use = "dropping the bond closes the watch, which ends the worker"]
pub(in crate::platform) struct BrainBond {
    _watch: ParentWatch,
}

/// Arms the watch on the brain, the worker's parent, before the worker reads any request, then
/// starts the thread that ends the process on the first loss verdict or when the watch closes.
///
/// # Errors
/// The watch couldn't be armed, or its waiting thread couldn't start; the worker must then exit
/// without serving.
pub(in crate::platform) fn bind_to_brain() -> Result<BrainBond, Unconfirmed> {
    bind_with(ParentWatch::arm, end)
}

fn bind_with(
    arm: impl FnOnce() -> Result<(u32, ParentWatch), Unconfirmed>,
    end: impl FnOnce() + Send + 'static,
) -> Result<BrainBond, Unconfirmed> {
    let (_, watch) = arm()?;
    end_on_loss(watch.loss(), end)?;
    Ok(BrainBond { _watch: watch })
}

/// Calls `end` once `loss` holds a terminal verdict or its sender is gone.
fn end_on_loss(
    mut loss: watch::Receiver<Verdict>,
    end: impl FnOnce() + Send + 'static,
) -> Result<(), Unconfirmed> {
    let thread_error = |error: std::io::Error| Unconfirmed::Thread(error.raw_os_error());
    let waiter = runtime::Builder::new_current_thread()
        .build()
        .map_err(thread_error)?;
    thread::Builder::new()
        .name("brain-bond".into())
        .spawn(move || {
            waiter.block_on(Verdict::wait(&mut loss));
            end();
        })
        .map_err(thread_error)?;
    Ok(())
}

fn end() {
    // SAFETY: _exit only takes a status; it ends the process without running exit handlers, so
    // nothing the worker still holds is flushed or torn down by another thread mid-use.
    unsafe { libc::_exit(ORPHANED) }
}

#[cfg(test)]
mod tests;
